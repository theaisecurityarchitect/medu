//! Content that floats to the top or bottom of a column or page.

use std::time::{Duration, Instant};

use medu::font::FontBook;
use medu::frame::{Frame, Item};
use medu::geom::{Point, Transform};
use medu::layout::pages::Layout;
use medu::{Error, Limits};

fn try_layout(json: &str) -> Result<Layout, Error> {
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).unwrap_or_else(|e| panic!("{e}\n{json:.300}"));
    medu::layout(&doc, &FontBook::new(), &limits)
}

fn layout_of(json: &str) -> Layout {
    try_layout(json).unwrap_or_else(|e| panic!("{e}\n{json:.300}"))
}

/// The runs of text of a page with the places they start at.
fn runs(layout: &Layout, page: usize) -> Vec<(String, f64, f64)> {
    fn visit(frame: &Frame, ts: Transform, out: &mut Vec<(String, f64, f64)>) {
        for (pos, item) in &frame.items {
            let here = ts.pre_concat(Transform::translate(pos.x, pos.y));
            match item {
                Item::Text(run) => {
                    let p = here.apply(Point::default());
                    out.push((run.text.clone(), p.x, p.y));
                }
                Item::Group(g) => visit(&g.frame, here.pre_concat(g.transform), out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    visit(&layout.pages[page].frame, Transform::IDENTITY, &mut out);
    out
}

/// The page, column and height of a word that is in the document once.
fn at(layout: &Layout, word: &str) -> (usize, f64, f64) {
    let mut found = Vec::new();
    for page in 0..layout.pages.len() {
        for (text, x, y) in runs(layout, page) {
            if text.contains(word) {
                found.push((page, x, y));
            }
        }
    }
    assert_eq!(found.len(), 1, "{word}: {found:?}");
    found[0]
}

fn float(word: &str, height: &str, more: &str) -> String {
    format!(
        r#"{{"type":"place","float":true{more},"content":[{{"type":"block","height":"{height}","content":["{word}"]}}]}}"#
    )
}

fn lines(prefix: &str, n: usize) -> String {
    (0..n)
        .map(|i| format!("\"{prefix}{i:03}.\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// Every line is there once, below the one before or in a later column.
fn assert_in_order(layout: &Layout, prefix: &str, n: usize) {
    let mut last = (0, 0.0, 0.0);
    for i in 0..n {
        let here = at(layout, &format!("{prefix}{i:03}."));
        let after = here.0 > last.0
            || (here.0 == last.0
                && (here.1 > last.1 + 1.0 || ((here.1 - last.1).abs() < 1.0 && here.2 > last.2)));
        assert!(i == 0 || after, "{prefix}{i}: {here:?} after {last:?}");
        assert!(here.2 < layout.pages[here.0].frame.size.h);
        last = here;
    }
}

#[test]
fn text_makes_room_at_the_top_and_bottom() {
    for (align, scope, columns) in [
        (r#","align":"top""#, "", 1),
        (r#","align":"bottom""#, "", 1),
        (r#","align":"top","scope":"page""#, "", 2),
        (r#","align":"bottom","scope":"page""#, "", 2),
    ] {
        // Named in every part of the page, also when a column is full.
        for before in [0, 5, 30] {
            let json = format!(
                r#"{{"medu":1,"page":{{"paper":"a5","columns":{columns}}},"content":[{}{},{}]}}"#,
                if before == 0 {
                    String::new()
                } else {
                    lines("a", before) + ","
                },
                float("FLOAT", "3cm", &format!("{align}{scope}")),
                lines("b", 60)
            );
            let layout = layout_of(&json);
            assert_in_order(&layout, "a", before);
            assert_in_order(&layout, "b", 60);
            let (page, _, y) = at(&layout, "FLOAT");
            let body: Vec<f64> = runs(&layout, page)
                .into_iter()
                .filter(|(t, _, _)| !t.contains("FLOAT"))
                .map(|(_, _, y)| y)
                .collect();
            let cm3 = 3.0 * 72.0 / 2.54;
            if align.contains("top") {
                assert!(body.iter().all(|b| *b > y + cm3), "{align} {before}");
            } else {
                assert!(body.iter().all(|b| *b < y), "{align} {before}");
            }
        }
    }
}

#[test]
fn floats_keep_their_order_and_flush_lets_none_pass() {
    let json = format!(
        r#"{{"medu":1,"page":{{"paper":"a6"}},"content":["start",{},{},{},{},{{"type":"flush"}},"after",{}]}}"#,
        float("F1", "8cm", ""),
        float("F2", "8cm", ""),
        float("F3", "1cm", ""),
        lines("t", 5),
        lines("u", 5),
    );
    let layout = layout_of(&json);
    let places: Vec<_> = ["F1", "F2", "F3"].map(|f| at(&layout, f)).to_vec();
    assert!(
        places.is_sorted_by(|a, b| a.0 < b.0 || (a.0 == b.0 && a.2 < b.2)),
        "{places:?}"
    );
    assert!(at(&layout, "after").0 >= places[2].0);
    assert_in_order(&layout, "u", 5);
}

/// A float over all columns that fits only the next page is on it, even when
/// nothing else is, and nothing named after a flush comes before it.
#[test]
fn a_wide_float_at_the_end_gets_a_page() {
    for before in 0..70 {
        let json = format!(
            r#"{{"medu":1,"page":{{"paper":"a6","columns":2}},"content":["first",{}{}{}]}}"#,
            lines("a", before),
            if before == 0 { "" } else { "," },
            float("WIDE", "6cm", r#","scope":"page""#)
        );
        at(&layout_of(&json), "WIDE");
        let json = json.replace("]}]}]}", r#"]}]},{"type":"flush"},"LAST"]}"#);
        let layout = layout_of(&json);
        assert!(at(&layout, "LAST").0 >= at(&layout, "WIDE").0, "{before}");
    }
}

#[test]
fn figures_float_with_number_caption_and_reference() {
    let layout = layout_of(
        r#"{"medu":1,"page":{"columns":2,"numbering":"1"},"content":[
        {"type":"outline","target":"figure","title":"List"},
        {"type":"colbreak"},
        ["See ",{"type":"ref","to":"f"}," on ",{"type":"ref","to":"f","form":"page"},"."],
        {"type":"figure","label":"f","placement":"top","scope":"page","caption":["Wide",{"type":"footnote","content":"of the caption"}],"content":["DRAWN"]}]}"#,
    );
    let text: String = runs(&layout, 0).into_iter().map(|(t, _, _)| t).collect();
    let text: String = text.split_whitespace().collect();
    assert!(text.contains("Figure1:Wide1"), "{text}");
    assert!(text.contains("SeeFigure1onpage1."), "{text}");
    assert!(text.contains("ofthecaption"), "{text}");
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
    assert!(at(&layout, "DRAWN").2 < at(&layout, "List").2);
}

#[test]
fn floats_span_the_columns_of_a_block() {
    for balance in [true, false] {
        let json = format!(
            r#"{{"medu":1,"content":["before",{{"type":"columns","count":2,"balance":{balance},"content":[{},{}]}},"after"]}}"#,
            lines("c", 20),
            float("WIDE", "2cm", r#","align":"top","scope":"page""#),
        );
        let layout = layout_of(&json);
        assert_in_order(&layout, "c", 20);
        let wide = at(&layout, "WIDE").2;
        assert!(at(&layout, "before").2 < wide && wide < at(&layout, "c000.").2);
        assert!(at(&layout, "after").2 > at(&layout, "c019.").2);
        if balance {
            assert!((at(&layout, "c000.").2 - at(&layout, "c010.").2).abs() < 0.1);
        }
    }
}

/// A heading that moves to the next page takes no float with it twice.
#[test]
fn a_heading_that_moves_on_doubles_no_float() {
    for before in 10..24 {
        for scope in ["", r#","scope":"page""#] {
            let json = format!(
                r#"{{"medu":1,"page":{{"paper":"a6","columns":2}},"content":[{},{{"type":"heading","text":"HEAD"}},{},{{"type":"block","breakable":false,"height":"3cm","content":["BLOCK"]}},{}]}}"#,
                lines("a", before),
                float("FLOAT", "1cm", scope),
                lines("b", 9),
            );
            let layout = layout_of(&json);
            let (head, block) = (at(&layout, "HEAD"), at(&layout, "BLOCK"));
            assert!(
                head.0 == block.0 && (head.1 - block.1).abs() < 1.0,
                "{before} {scope}"
            );
            at(&layout, "FLOAT");
            assert_in_order(&layout, "a", before);
            assert_in_order(&layout, "b", 9);
        }
    }
}

#[test]
fn odd_floats_end() {
    let started = Instant::now();
    for columns in [1, 2, 16] {
        for scope in ["", r#","scope":"page""#] {
            for height in ["0pt", "1cm", "500cm"] {
                for page in [
                    r#""paper":"a6""#,
                    r#""width":"30pt","height":"20pt","margin":0"#,
                    r#""height":"auto""#,
                ] {
                    let some = vec![float("", height, scope); 12].join(",");
                    let json = format!(
                        r#"{{"medu":1,"page":{{{page},"columns":{columns}}},"content":["a",{some},["b",{{"type":"footnote","content":"n"}}],{{"type":"flush"}},{some}]}}"#
                    );
                    layout_of(&json);
                }
            }
        }
    }
    // Many on one page, each of which makes the columns lower.
    let many = vec![float("", "0.1pt", r#","scope":"page","clearance":0"#); 300].join(",");
    layout_of(&format!(
        r#"{{"medu":1,"page":{{"columns":2}},"content":[{},{many}]}}"#,
        lines("t", 40)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(40),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn what_has_no_effect_is_reported() {
    for element in [
        r#"{"type":"place","scope":"page","content":["x"]}"#,
        r#"{"type":"figure","scope":"page","content":["x"]}"#,
        r#"{"type":"place","float":true,"align":"horizon","content":["x"]}"#,
    ] {
        let layout = layout_of(&format!(r#"{{"medu":1,"content":[{element}]}}"#));
        assert_eq!(layout.warnings.len(), 1, "{element}: {:?}", layout.warnings);
    }
}
