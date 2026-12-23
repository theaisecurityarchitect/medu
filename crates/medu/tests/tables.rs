//! Tables with headings, rules and places, and content that follows the room.

use medu::font::FontBook;
use medu::frame::{Frame, Item, Role};
use medu::model::Heads;
use medu::{Document, Limits};
use serde_json::{Value, json};

/// A piece of a page: text, or a line with its extent.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    page: usize,
    x: f64,
    y: f64,
    size: (f64, f64),
    text: String,
    /// What the cell around it is a heading of.
    heads: Option<Heads>,
    /// Whether a screen reader leaves it out.
    artifact: bool,
}

fn parse(doc: &Value) -> Result<Document, String> {
    medu::parse(&doc.to_string(), &Limits::default()).map_err(|e| e.to_string())
}

fn page(content: Value) -> Value {
    json!({ "medu": 1, "size": "10pt", "page": { "width": 300, "height": 200, "margin": 20 }, "content": content })
}

fn visit(frame: &Frame, at: &Piece, out: &mut Vec<Piece>) {
    for (pos, item) in &frame.items {
        let mut piece = Piece {
            x: at.x + pos.x,
            y: at.y + pos.y,
            ..at.clone()
        };
        match item {
            Item::Text(run) => {
                piece.text = run.text.clone();
                out.push(piece);
            }
            Item::Shape(s) => {
                for p in &s.path {
                    if let medu::frame::PathItem::Line(p) = p {
                        piece.size = (piece.size.0.max(p.x), piece.size.1.max(p.y));
                    }
                }
                out.push(piece);
            }
            Item::Group(g) => {
                for tag in &g.tags {
                    match &tag.role {
                        Role::Cell { heads, .. } => piece.heads = Some(*heads),
                        Role::Artifact(_) => piece.artifact = true,
                        _ => {}
                    }
                }
                visit(&g.frame, &piece, out);
            }
            _ => {}
        }
    }
}

fn layout(content: Value) -> (Vec<Piece>, Vec<String>) {
    let doc = parse(&page(content)).expect("a valid document");
    let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
    let mut all = Vec::new();
    for (i, page) in out.pages.iter().enumerate() {
        let at = Piece {
            page: i,
            x: 0.0,
            y: 0.0,
            size: (0.0, 0.0),
            text: String::new(),
            heads: None,
            artifact: false,
        };
        visit(&page.frame, &at, &mut all);
    }
    (all, out.warnings)
}

fn texts(pieces: &[Piece], page: usize) -> Vec<&str> {
    let on = pieces.iter().filter(|p| p.page == page);
    on.map(|p| p.text.trim())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Horizontal lines as (x, y, width).
fn rules(pieces: &[Piece]) -> Vec<(f64, f64, f64)> {
    let lying = pieces.iter().filter(|p| p.size.0 > 0.0 && p.size.1 == 0.0);
    lying.map(|p| (p.x, p.y, p.size.0)).collect()
}

fn heading(level: usize, text: &str) -> Value {
    json!({ "type": "row", "header": level, "cells": [text] })
}

#[test]
fn headings_are_repeated_until_the_next_of_their_level() {
    let mut rows = vec![heading(1, "A"), heading(2, "A1")];
    rows.extend((0..8).map(|i| json!([format!("a{i}")])));
    rows.push(heading(2, "A2"));
    rows.extend((0..2).map(|i| json!([format!("b{i}")])));
    rows.push(heading(1, "B"));
    rows.extend((0..8).map(|i| json!([format!("c{i}")])));
    let (pieces, warnings) =
        layout(json!([{ "type": "table", "columns": 1, "header": [["H"]], "rows": rows }]));
    assert!(warnings.is_empty(), "{warnings:?}");
    let pages: Vec<Vec<&str>> = (0..4).map(|p| texts(&pieces, p)).collect();
    assert_eq!(pages[0][..4], ["H", "A", "A1", "a0"]);
    assert_eq!(pages[1][..4], ["H", "A", "A1", "a6"]);
    // A new heading of level 1 ends those below it.
    let third = &pages[2];
    assert_eq!(third[..2], ["H", "B"], "{pages:?}");
    assert!(!third.contains(&"A2"), "{pages:?}");
    // What is repeated is read out once.
    for p in pieces
        .iter()
        .filter(|p| ["H", "A", "A1"].contains(&&*p.text))
    {
        assert_eq!(p.artifact, p.page > 0, "{p:?}");
        assert!(p.artifact || p.heads == Some(Heads::Column), "{p:?}");
    }
}

#[test]
fn a_heading_is_never_the_last_row_of_a_page() {
    for before in 0..8 {
        let mut rows: Vec<Value> = (0..before).map(|i| json!([format!("r{i}")])).collect();
        rows.extend([heading(1, "Head"), heading(2, "Sub"), json!(["after"])]);
        let (pieces, _) = layout(json!([{ "type": "table", "columns": 1, "rows": rows }]));
        let page = |t: &str| pieces.iter().find(|p| p.text == t).map(|p| p.page);
        assert_eq!(page("Head"), page("after"), "{before}");
        assert_eq!(page("Sub"), page("after"), "{before}");
    }
}

#[test]
fn a_row_longer_than_a_page_is_divided_under_its_heading() {
    let long = "word ".repeat(500);
    let (pieces, _) = layout(
        json!([{ "type": "table", "columns": 1, "rows": [heading(1, "Head"), [long], ["end"]] }]),
    );
    let last = pieces.iter().map(|p| p.page).max().expect("pages");
    assert!(last >= 3, "{last}");
    for page in 0..=last {
        assert_eq!(texts(&pieces, page).first(), Some(&"Head"), "{page}");
    }
    let words: usize = pieces.iter().map(|p| p.text.matches("word").count()).sum();
    assert_eq!(words, 500);
}

#[test]
fn rules_stand_where_they_are_told_to() {
    let table = |rules: Value| {
        json!([{ "type": "table", "columns": [50, 50, 50], "stroke": "none", "rules": rules,
            "rows": [["a", "b", "c"], [{ "type": "cell", "colspan": 2, "content": "d" }, "e"], ["f", "g", "h"]] }])
    };
    let (pieces, _) = layout(table(
        json!([{ "under": 1, "from": 2, "to": 3, "stroke": "2pt" }]),
    ));
    let found = rules(&pieces);
    assert_eq!(found.len(), 1, "{found:?}");
    // Half the thickness closes the corners on both sides.
    assert!((found[0].0 - 69.0).abs() < 1e-6 && (found[0].2 - 102.0).abs() < 1e-6);
    // The last row may be counted from the end.
    let (a, _) = layout(table(json!([{ "under": -1 }])));
    let (b, _) = layout(table(json!([{ "under": 3 }])));
    assert_eq!((rules(&a).len(), rules(&a)), (1, rules(&b)));
    // No line goes through a cell that covers the place.
    let (pieces, _) = layout(table(json!([{ "after": 1 }])));
    let upright = pieces.iter().filter(|p| p.size.1 > 0.0).count();
    assert_eq!(upright, 2);
    let (_, warnings) = layout(table(json!([{ "under": 4 }, { "after": 1, "from": 9 }])));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for odd in [json!([{}]), json!([{ "under": 1, "after": 1 }])] {
        assert!(parse(&page(table(odd))).is_err());
    }
}

#[test]
fn a_rule_takes_lines_away() {
    let table = |rules: Value| json!([{ "type": "table", "columns": 1, "stroke": "1pt", "rules": rules, "rows": [["a"], ["b"]] }]);
    let (all, _) = layout(table(json!([])));
    let (less, _) = layout(table(json!([{ "under": 1, "stroke": "none" }])));
    assert_eq!((rules(&all).len(), rules(&less).len()), (3, 2));
}

#[test]
fn cells_go_to_their_column() {
    let cell =
        |column: Value, text: &str| json!({ "type": "cell", "column": column, "content": text });
    let (pieces, warnings) = layout(json!([{ "type": "table", "columns": [50, 50, 50], "rows": [
        [cell(json!(3), "c"), cell(json!(1), "a"), "b"],
        ["x", "y"],
    ] }]));
    let x = |t: &str| pieces.iter().find(|p| p.text == t).map(|p| p.x);
    assert_eq!(
        (x("a"), x("b"), x("c")),
        (Some(25.0), Some(75.0), Some(125.0))
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    // One that would be lost is a mistake.
    for column in [1, 4] {
        let doc = json!({ "medu": 1, "content": [{ "type": "table", "columns": 3,
            "rows": [["x", cell(json!(column), "lost")]] }] });
        let e = medu::parse(&doc.to_string(), &Limits::default()).unwrap_err();
        assert!(e.to_string().contains("/content/0/rows/0"), "{e}");
    }
    // Cells end at a heading within the table, and what follows has its room.
    let (_, warnings) = layout(json!([{ "type": "table", "columns": 2, "rows": [
        [{ "type": "cell", "rowspan": 9, "content": "a" }, "b"], ["c"], heading(1, "g"), ["d", "e"]
    ] }]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    // Columns that are only named are counted too.
    let (pieces, warnings) =
        layout(json!([{ "type": "table", "rows": [[cell(json!(3), "c")], ["a", "b", "d"]] }]));
    assert_eq!((texts(&pieces, 0).len(), warnings.len()), (4, 0));
}

#[test]
fn cells_end_with_their_part_of_the_table() {
    let (pieces, warnings) = layout(json!([{ "type": "table", "columns": 2,
        "header": [[{ "type": "cell", "rowspan": 3, "content": "h" }, "i"]],
        "rows": [["a", { "type": "cell", "rowspan": 2, "content": "b" }],
                 [{ "type": "cell", "colspan": 2, "content": "c" }], heading(1, "g"), ["d", "e"]] }]));
    assert_eq!(texts(&pieces, 0), ["h", "i", "a", "b", "c", "g", "d", "e"]);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
}

#[test]
fn columns_can_name_their_rows() {
    let (pieces, _) = layout(json!([{ "type": "table", "header-columns": 1,
        "header": [["", "2026"]],
        "rows": [["Kiel", "1"], [{ "type": "cell", "heads": "none", "content": "Note" }, "2"]] }]));
    let heads = |t: &str| pieces.iter().find(|p| p.text == t).and_then(|p| p.heads);
    assert_eq!(heads("2026"), Some(Heads::Column));
    assert_eq!(heads("Kiel"), Some(Heads::Row));
    assert_eq!(
        (heads("1"), heads("Note")),
        (Some(Heads::None), Some(Heads::None))
    );
}

#[test]
fn rows_have_settings_of_their_own() {
    let (pieces, _) = layout(json!([{ "type": "table", "columns": 1, "rows": [
        { "type": "row", "height": 40, "cells": ["tall"] }, ["next"]] }]));
    let y = |t: &str| pieces.iter().find(|p| p.text == t).map_or(0.0, |p| p.y);
    assert!((y("next") - y("tall") - 40.0).abs() < 1e-6);
    for odd in [
        json!({ "cells": ["a"] }),
        json!({ "type": "row", "header": 0, "cells": ["a"] }),
        json!({ "type": "row", "header": 7, "cells": ["a"] }),
        json!({ "type": "row", "height": "1fr", "cells": ["a"] }),
    ] {
        let doc = page(json!([{ "type": "table", "rows": [odd] }]));
        assert!(parse(&doc).is_err(), "{odd}");
    }
}

#[test]
fn items_may_bring_their_number() {
    let (pieces, _) = layout(json!([
        { "type": "enum", "items": ["a", { "number": 5, "content": "b" }, "c"] },
        { "type": "enum", "reversed": true, "items": ["a", { "number": 7, "content": "b" }, "c"] },
    ]));
    let numbers = texts(&pieces, 0);
    let numbers: Vec<&str> = numbers.into_iter().filter(|t| t.ends_with('.')).collect();
    assert_eq!(numbers, ["1.", "5.", "6.", "3.", "7.", "6."]);
    for odd in [
        json!({ "type": "enum", "start": -1, "items": ["a"] }),
        json!({ "type": "enum", "items": [{ "number": -1, "content": "a" }] }),
        json!({ "type": "enum", "items": [{ "number": 1, "text": "a" }] }),
    ] {
        assert!(parse(&page(json!([odd]))).is_err(), "{odd}");
    }
}

/// The scale of the only group that is scaled, and the size of what is in it.
fn scale(content: Value) -> f64 {
    fn find(frame: &Frame) -> Option<f64> {
        frame.items.iter().find_map(|(_, item)| match item {
            Item::Group(g) if (g.transform.sx - 1.0).abs() > 1e-9 => Some(g.transform.sx),
            Item::Group(g) => find(&g.frame),
            _ => None,
        })
    }
    let doc = parse(&page(content)).expect("a valid document");
    let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
    find(&out.pages[0].frame).unwrap_or(1.0)
}

#[test]
fn content_is_made_to_fit() {
    let rect = |w: f64, h: f64| json!([{ "type": "rect", "width": w, "height": h }]);
    let fit = |more: Value, content: Value| {
        let mut fit = json!({ "type": "fit", "content": content });
        for (k, v) in more.as_object().expect("an object") {
            fit[k] = v.clone();
        }
        scale(json!([fit]))
    };
    let near = |a: f64, b: f64| (a - b).abs() < 0.003 * b;
    // The page has room for 260 by 160 points.
    assert!(near(fit(json!({}), rect(520.0, 10.0)), 0.5));
    assert!(near(fit(json!({}), rect(10.0, 640.0)), 0.25));
    assert!(near(fit(json!({ "width": 40 }), rect(80.0, 10.0)), 0.5));
    assert!(near(fit(json!({}), rect(130.0, 20.0)), 1.0));
    assert!(near(fit(json!({ "grow": true }), rect(130.0, 20.0)), 2.0));
    // Text that shrinks gets more words in a line, so it stays larger than
    // the height alone would have it.
    let text = json!(["word ".repeat(400)]);
    let s = fit(json!({ "height": 80 }), text.clone());
    let whole = fit(json!({ "height": 160 }), text);
    assert!(0.2 < s && s < whole && whole < 1.0, "{s} {whole}");
}

#[test]
fn the_first_version_that_fits_is_chosen() {
    let option = |w: f64, name: &str| json!([{ "type": "block", "width": w, "content": [name] }]);
    let choose = |options: Value| {
        let (pieces, _) = layout(json!([{ "type": "choose", "options": options }]));
        texts(&pieces, 0).join(" ")
    };
    let (wide, middle, small) = (
        option(400.0, "wide"),
        option(200.0, "middle"),
        option(50.0, "small"),
    );
    assert_eq!(choose(json!([wide, middle, small])), "middle");
    assert_eq!(choose(json!([small, middle])), "small");
    assert_eq!(choose(json!([wide, wide])), "wide");
}

#[test]
fn what_is_tried_holds_nothing_that_counts() {
    for (odd, word) in [
        (json!({ "type": "choose", "options": [] }), "options"),
        (
            json!({ "type": "choose", "options": [["a"], [{ "type": "heading", "text": "b" }]] }),
            "heading",
        ),
        (
            json!({ "type": "choose", "options": [[["a", { "type": "footnote", "content": "b" }]]] }),
            "footnote",
        ),
        // The work would double with every level.
        (
            json!({ "type": "fit", "content": [{ "type": "hide", "content": [{ "type": "fit", "content": ["a"] }] }] }),
            "each other",
        ),
    ] {
        let err = parse(&page(json!([odd]))).expect_err(word);
        assert!(err.contains(word), "{err}");
    }
}

#[test]
fn a_word_wider_than_the_room_does_not_fit() {
    let long = "Donaudampfschifffahrtsgesellschaft";
    let word = json!({ "type": "paragraph", "hyphenate": false, "text": long });
    let choose = json!([{ "type": "choose", "width": 60, "options": [[word], ["short"]] }]);
    assert_eq!(texts(&layout(choose).0, 0), ["short"]);
    let s = scale(json!([{ "type": "fit", "width": 60, "content": [word] }]));
    assert!(s < 0.5, "{s}");
    let wide = scale(json!([{ "type": "fit", "width": 250, "content": [word] }]));
    assert!((wide - 1.0).abs() < 1e-9, "{wide}");
}

#[test]
fn a_row_under_a_high_heading_uses_the_whole_page() {
    let (pieces, _) = layout(json!([{ "type": "table", "columns": [60, 200], "rows": [
        { "type": "row", "header": 1, "height": 90, "cells": ["high"] },
        ["x", "word ".repeat(300)]] }]));
    let lines = |page| {
        let on = pieces
            .iter()
            .filter(|p| p.page == page && p.text.contains("word"));
        let mut ys: Vec<i64> = on.map(|p| p.y.round() as i64).collect();
        ys.dedup();
        ys.len()
    };
    // The heading is not repeated, and no room is left where it would be.
    assert!(!texts(&pieces, 1).contains(&"high"));
    assert!(lines(1) > 2 * lines(0), "{} {}", lines(0), lines(1));
}

#[test]
fn a_spanning_cell_is_never_higher_than_its_rows() {
    let rows = json!([
        [{ "type": "cell", "rowspan": 2, "content": "word ".repeat(16) }, "a"],
        { "type": "row", "height": 15, "cells": ["b"] },
        ["next", "c"]]);
    let (pieces, _) = layout(json!([{ "type": "table", "columns": [60, 60], "rows": rows }]));
    let last = pieces.iter().filter(|p| p.text.contains("word"));
    let last = last.map(|p| p.y).fold(0.0, f64::max);
    let y = |t: &str| pieces.iter().find(|p| p.text == t).expect("a text").y;
    assert!(last < y("next") && y("b") - y("a") > 40.0, "{last}");
}

#[test]
fn with_gaps_every_cell_has_its_own_lines() {
    let table = |more: Value| {
        let mut t = json!({ "type": "table", "columns": [50, 50], "column-gutter": 10, "row-gutter": 10,
            "stroke": "1pt", "rows": [["a", "b"], ["c", "d"]] });
        for (k, v) in more.as_object().expect("an object") {
            t[k] = v.clone();
        }
        let pieces = layout(json!([t])).0;
        let standing = pieces.iter().filter(|p| p.size.1 > 0.0 && p.size.0 == 0.0);
        (
            rules(&pieces).iter().map(|r| r.1.round()).collect(),
            standing.map(|p| p.x.round()).collect(),
        )
    };
    let count = |v: &[f64]| {
        let mut v = v.to_vec();
        v.sort_by(f64::total_cmp);
        v.dedup();
        v.len()
    };
    let all: (Vec<f64>, Vec<f64>) = table(json!({}));
    assert_eq!((count(&all.0), count(&all.1)), (4, 4), "{all:?}");
    // Taking a rule away takes the lines on both sides of the gap.
    let less = table(json!({ "rules": [{ "after": 1, "stroke": "none" }] }));
    assert_eq!((count(&less.0), count(&less.1)), (4, 2), "{less:?}");
    let less = table(json!({ "rules": [{ "under": 1, "stroke": "none" }] }));
    assert_eq!((count(&less.0), count(&less.1)), (2, 4), "{less:?}");
    // The line of one cell is not drawn at the cell across the gap.
    let one = table(json!({ "stroke": "none", "rows": [
        ["a", { "type": "cell", "content": "b", "stroke": { "left": "2pt" } }], ["c", "d"]] }));
    assert_eq!((one.0.len(), one.1.len()), (0, 1), "{one:?}");
}

#[test]
fn odd_heights_and_numbers() {
    let row = |height: &str| json!([{ "type": "table", "columns": 1, "rows": [{ "type": "row", "height": height, "cells": ["a"] }, ["b"]] }]);
    assert!(parse(&page(row("-5pt"))).is_err());
    assert!(parse(&page(row("1fr"))).is_err());
    // A share of a page without a height is as high as needed.
    let mut doc = page(row("50%"));
    doc["page"]["height"] = json!("auto");
    let doc = parse(&doc).expect("a valid document");
    let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
    let mut all = Vec::new();
    for (_, item) in &out.pages[0].frame.items {
        if let Item::Group(g) = item {
            all.push(g.frame.size.h);
        }
    }
    assert!(out.pages[0].frame.size.h > 60.0, "{all:?}");
    let cell = json!([{ "type": "table", "columns": 1, "rows": [[{ "type": "cell", "column": 0, "content": "a" }]] }]);
    assert!(parse(&page(cell)).is_err());
    let (_, warnings) = layout(
        json!([{ "type": "enum", "reversed": true, "items": ["a", { "number": 1, "content": "b" }, "c"] }]),
    );
    assert!(
        warnings.len() == 1 && warnings[0].contains("below 1"),
        "{warnings:?}"
    );
    let (_, warnings) =
        layout(json!([{ "type": "enum", "reversed": true, "items": ["a", "b", "c"] }]));
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn rows_and_columns_of_a_grid_stand_apart() {
    let rows = json!([["Net", "1000"], ["Total", "1190"]]);
    // How far the second row is below the first, and the second column from the
    // first one.
    let gaps = |more: Value| {
        let mut grid = json!({ "type": "grid", "columns": 2, "rows": rows });
        for (key, value) in more.as_object().unwrap() {
            grid[key] = value.clone();
        }
        let (pieces, warnings) = layout(json!([grid]));
        assert!(warnings.is_empty(), "{warnings:?}");
        let of = |text: &str| pieces.iter().find(|p| p.text == text).unwrap();
        (of("Total").y - of("Net").y, of("1000").x - of("Net").x)
    };
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    let none = json!({ "row_gutter": 0, "column-gutter": 0 });
    let touching = gaps(none);
    let usual = gaps(json!({}));
    assert!(near(usual.0, touching.0 + 6.5), "{usual:?} {touching:?}");
    assert!(near(usual.1, touching.1 + 10.0), "{usual:?} {touching:?}");
    // What is said counts, and one of the two alone as well.
    let one = gaps(json!({ "row-gutter": 2 }));
    assert!(near(one.0, touching.0 + 2.0) && near(one.1, usual.1));
    // Where something is drawn or measured the cells may be meant to touch.
    for more in [
        json!({ "stroke": "1pt" }),
        json!({ "fill": "#eeeeee" }),
        json!({ "rows": [[{ "type": "cell", "fill": "red", "content": "Net" }, "1000"], ["Total", "1190"]] }),
    ] {
        let found = gaps(more.clone());
        assert!(near(found.0, touching.0), "{more} {found:?} {touching:?}");
    }
    let padded = gaps(json!({ "inset": 1 }));
    assert!(near(padded.0, touching.0 + 2.0), "{padded:?}");
    // Nothing is drawn or padded here.
    for more in [
        json!({ "stroke": "none" }),
        json!({ "stroke": 0 }),
        json!({ "fill": "none" }),
        json!({ "inset": 0 }),
        json!({ "row_heights": [30] }),
    ] {
        let found = gaps(more.clone());
        assert!(
            found.0 >= usual.0 && near(found.1, usual.1),
            "{more} {found:?}"
        );
    }
    let narrow = gaps(json!({ "width": 60 }));
    assert!(near(narrow.0, usual.0), "{narrow:?}");
    let (pieces, _) = layout(json!([{ "type": "grid", "columns": 2, "rows": [
        [{ "type": "rect", "width": 20, "height": 20, "fill": "red" }, ""],
        [{ "type": "rect", "width": 20, "height": 20, "fill": "red" }]] }]));
    assert!(near(pieces[1].y - pieces[0].y, 20.0), "{pieces:?}");
    let high = gaps(json!({ "row_heights": [20, 20] }));
    assert!(near(high.0, 20.0), "{high:?}");
    // Columns of a given width could become too wide with a gap.
    let halves = gaps(json!({ "columns": ["50%", "50%"] }));
    assert!(
        near(halves.1, 130.0) && near(halves.0, usual.0),
        "{halves:?}"
    );
}
