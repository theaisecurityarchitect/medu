//! Documents as web pages.
#![cfg(feature = "bundled-fonts")]

use medu::{Files, FontBook, Input, Limits, RenderedHtml};
use serde_json::{Value, json};

fn made(doc: &Value) -> RenderedHtml {
    let json = doc.to_string();
    let input = Input {
        json: &json,
        data: None,
        fonts: &FontBook::new(),
        files: &Files::default(),
        limits: &Limits::default(),
    };
    let made = medu::render_html(&input).unwrap();
    balanced(&made.html);
    made
}

/// What stands in the body of a document with this content.
fn body(content: Value) -> String {
    body_of(&json!({ "medu": 1, "content": content }))
}

fn body_of(doc: &Value) -> String {
    let html = made(doc).html;
    let from = html.find("<body>\n").unwrap() + 7;
    html[from..html.find("</body>").unwrap()].to_owned()
}

fn tags(html: &str) -> impl Iterator<Item = &str> {
    html.split('<')
        .skip(1)
        .map(|t| t.split('>').next().unwrap())
}

/// All elements end in the order in which they begin, and what may hold only
/// text holds no block, which browsers would take apart.
fn balanced(html: &str) {
    let mut open: Vec<&str> = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for tag in tags(html) {
        if let Some(at) = tag.find(" id=\"") {
            let id = tag[at + 5..].split('"').next().unwrap();
            assert!(ids.insert(id.to_owned()), "{id} is there twice");
        }
        if let Some(name) = tag.strip_prefix('/') {
            assert_eq!(open.pop(), Some(name), "</{name}>");
            continue;
        }
        let name = tag.split([' ', '/']).next().unwrap();
        if tag.ends_with('/') || ["meta", "br", "input", "!DOCTYPE"].contains(&name) {
            continue;
        }
        let block = [
            "p",
            "div",
            "ul",
            "ol",
            "table",
            "figure",
            "pre",
            "h1",
            "blockquote",
            "nav",
            "li",
        ];
        if block.contains(&name) {
            let text = ["p", "span", "a", "h1", "h2", "h3", "pre"];
            let around = open.iter().find(|t| text.contains(t));
            assert!(around.is_none(), "<{name}> in <{}>", around.unwrap());
        }
        if ["a", "input", "select", "textarea"].contains(&name) {
            assert!(!open.contains(&"a"), "<{name}> in a link");
        }
        open.push(name);
    }
    assert_eq!(open, Vec::<&str>::new());
    for tag in tags(html) {
        if let Some(at) = tag.find("href=\"#") {
            let id = tag[at + 7..].split('"').next().unwrap();
            assert!(
                html.contains(&format!("id=\"{id}\"")),
                "nothing is named {id}"
            );
        }
    }
}

#[test]
fn web_pages_keep_the_structure() {
    let html = body(json!([
        { "type": "title", "text": "Report" },
        { "type": "outline" },
        { "type": "heading", "text": "First", "label": "one" },
        ["See ", { "type": "ref", "to": "one" }, " and ", { "type": "strong", "text": "this" }, "."],
        { "type": "heading", "level": 2, "text": "Second" },
        { "type": "list", "items": ["a", "b"] },
        { "type": "enum", "items": ["a"] },
        { "type": "quote", "block": true, "content": ["Said."] },
        { "type": "table", "columns": 2, "header": [["H", "I"]], "rows": [["1", "2"]] },
        { "type": "figure", "caption": "Shape", "content": [{ "type": "circle" }] },
        { "type": "code", "text": "a\n  b < c" }
    ]));
    for what in [
        ">Report</h1>",
        "<nav>",
        ">First</h2>",
        ">Second</h3>",
        "<strong>this</strong>",
        "<ul role=\"list\">",
        "<ol role=\"list\">",
        "<span class=\"label\">1.</span>",
        "<blockquote>",
        "<th scope=\"col\"",
        "<td>1</td>",
        "<figcaption",
        "role=\"img\"",
        "<code>a\n  b &lt; c\n</code>",
    ] {
        assert!(html.contains(what), "{what} in {html}");
    }
    // Contents lead there, without a page.
    let nav = &html[html.find("<nav>").unwrap()..html.find("</nav>").unwrap()];
    assert!(nav.contains(">First</a></span></li>"), "{nav}");
}

#[test]
fn web_pages_run_and_load_nothing() {
    let nasty = "</style><script>alert(1)</script><img src=x onerror=alert(1)>\"'&";
    let made = made(&json!({ "medu": 1,
        "font": ["x\"};}</style><script>", "Libertinus Serif"],
        "info": { "title": nasty, "author": nasty, "subject": nasty, "keywords": [nasty] },
        "content": [
            { "type": "title", "text": nasty },
            [nasty, { "type": "link", "to": "javascript:alert(1)", "text": "x" },
             { "type": "link", "to": "https://example.org/\"><script>", "text": nasty }],
            { "type": "code", "text": nasty },
            { "type": "equation", "tex": "x", "alt": nasty },
            { "type": "figure", "content": [{ "type": "circle" }], "caption": nasty },
            { "type": "field", "name": "a", "description": nasty, "value": nasty },
            { "type": "field", "name": "long", "lines": 3, "value": format!("</textarea>{nasty}") },
            { "type": "field", "name": "c", "kind": "choice", "options": [{ "value": nasty, "text": nasty }] }
        ] }));
    for tag in tags(&made.html) {
        let name = tag.split(' ').next().unwrap();
        assert!(
            !["script", "img", "iframe", "link", "base", "object", "form"].contains(&name),
            "<{tag}>"
        );
    }
    assert!(!made.html.contains("javascript:"));
    assert_eq!(made.html.matches("</style>").count(), 1);
    assert_eq!(made.html.matches("</textarea>").count(), 1);
    assert!(made.html.contains("default-src 'none'"));
    // Not in the styles either.
    let style = &made.html[made.html.find("<style>").unwrap()..made.html.find("</style>").unwrap()];
    assert!(!style.contains("url(") && !style.contains("@import") && !style.contains("x\"}"));
}

#[test]
fn web_pages_show_all_their_text() {
    // White on a dark ground stays, white on white does not.
    let html = made(&json!({ "medu": 1, "content": [
        { "type": "block", "fill": "#101040", "content": [{ "type": "par", "color": "#ffffff", "text": "on dark" }] },
        { "type": "par", "color": "#fefefe", "text": "on paper" },
        { "type": "table", "columns": 1, "rows": [[
            { "type": "cell", "fill": "#101040", "content": [{ "type": "par", "color": "#ffffff", "text": "in a cell" }] }]] }
    ] }))
    .html;
    assert!(html.contains("<p>on paper</p>"), "{html}");
    assert!(html.contains("background:#101040"));
    let class = |text: &str| {
        let before = &html[..html.find(text).unwrap()];
        let class = before[before.rfind("class=\"").unwrap() + 7..]
            .split('"')
            .next();
        let rule = format!("body .{}{{", class.unwrap());
        let from = html.find(&rule).unwrap();
        html[from..from + html[from..].find('}').unwrap()].to_owned()
    };
    assert!(class("on dark").contains("color:#ffffff"));
    assert!(class("in a cell").contains("color:#ffffff"));
}

#[test]
fn text_of_web_pages_is_whole() {
    // Broken into many lines and pages on paper, with divided words.
    let long = "Donaudampfschifffahrtsgesellschaft und Versicherungswesen ".repeat(300);
    let html = made(&json!({ "medu": 1, "lang": "de", "hyphenate": true, "justify": true,
        "page": { "width": "6cm", "height": "8cm", "margin": "1cm", "numbering": "1", "header": ["Top"] },
        "content": [long] }))
    .html;
    assert!(html.contains(long.trim()), "the text has changed");
    // What stands on each page is there once, and its number is not.
    assert_eq!(html.matches("Top").count(), 1);
    assert!(html.contains("<header>\n<p>Top</p>\n</header>"));
    assert!(!html.contains("<footer>"));
    // What is written from the right comes in the order of reading.
    let html = body(
        json!(["Left to right, and more of that. ".repeat(2), { "type": "par", "lang": "ar", "dir": "rtl", "text": "مرحبا 123 (abc) نص" }]),
    );
    assert!(
        html.contains("dir=\"rtl\" lang=\"ar\">مرحبا 123 (abc) نص</p>"),
        "{html}"
    );
}

#[test]
fn notes_and_formulas_of_web_pages() {
    let html = body(json!(["Left to right, and more of that.",
        ["Word", { "type": "footnote", "content": "The note." }, " goes on (", { "type": "math", "tex": "a=b" }, ")."],
        { "type": "equation", "tex": "a &= b \\\\ &= c", "numbering": "(1)", "number_lines": true }
    ]));
    assert!(html.contains("role=\"doc-noteref\""), "{html}");
    assert!(html.contains("role=\"doc-backlink\""));
    assert!(html.find("The note.").unwrap() > html.find("goes on").unwrap());
    assert!(html.contains("vertical-align:"));
    // Every line has its number beside it, and each formula is read once.
    assert_eq!(html.matches("<div class=\"equation\">").count(), 2);
    assert_eq!(html.matches("role=\"img\"").count(), 2, "{html}");
}

#[test]
fn what_only_a_pdf_can_do_is_said() {
    let doc = json!({ "medu": 1, "pdf": { "encryption": { "password": "long enough" } }, "content": ["x"] });
    let warnings = made(&doc).warnings;
    assert!(
        warnings.iter().any(|w| w.contains("password")),
        "{warnings:?}"
    );
}

#[test]
fn examples_of_the_guide_are_web_pages() {
    let guide =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/FORMAT.md"));
    for block in guide.unwrap().split("```json\n").skip(1) {
        let json = block.split("```").next().unwrap();
        let mut files = Files::new();
        let logo = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/logo.png"));
        files.insert("logo.png", logo.unwrap());
        let input = Input {
            json,
            data: None,
            fonts: &FontBook::new(),
            files: &files,
            limits: &Limits::default(),
        };
        balanced(&medu::render_html(&input).unwrap().html);
    }
}

#[test]
fn boxes_in_a_line_keep_their_text_apart() {
    let html = body(json!([
        ["In ", { "type": "box", "content": ["100", "200"] }, " end"],
        ["100", { "type": "box", "width": "1cm" }, "200"],
        ["due ", { "type": "box", "content": ["5 EUR"] }, " now"],
        ["Sum ", { "type": "box", "content": [{ "type": "grid", "columns": 2, "rows": [["3", "4"]] }] }],
        ["q", { "type": "box", "content": [{ "type": "code", "text": "a b" }] }],
        { "type": "heading", "text": ["Head ", { "type": "box", "content": ["p1", { "type": "list", "items": ["a"] },
            { "type": "table", "columns": 1, "rows": [["c"]] }] }] },
        ["a ", { "type": "link", "to": "https://a.example", "text": ["x ", { "type": "field", "name": "f" },
            { "type": "footnote", "content": "note" }] }]
    ]));
    let text: String = {
        let html = html.replace("<br>", "|");
        let parts = html.split('<').filter_map(|t| t.split_once('>'));
        parts.map(|p| p.1).collect()
    };
    for what in ["In 100|200 end", "100 200", "due 5 EUR now"] {
        assert!(text.contains(what), "{what} in {text}");
    }
    assert!(html.contains("3</span></span><span"), "{html}");
    assert!(html.contains("role=\"listitem\""), "{html}");
    assert!(!html.contains("\"></a>"), "{html}");
}

/// A line that ends with a link that shows nothing more there.
#[test]
fn links_around_nothing_are_not_written() {
    let link =
        |to: &str, text: serde_json::Value| json!({ "type": "link", "to": to, "text": text });
    let boxed = json!({ "type": "box", "content": ["in"], "fill": "yellow" });
    let inner = link("https://b.example", json!([boxed]));
    let html = body(json!([[link("https://a.example", json!(["x ", inner]))]]));
    assert!(!html.contains("\"></a>"), "{html}");
    assert!(
        html.contains("<a href=\"https://b.example\"><span"),
        "{html}"
    );
}

#[test]
fn a_link_around_a_box_stays_one() {
    let to = "https://a.example";
    let boxed = |fill: &str, text: &str| json!({ "type": "box", "fill": fill, "content": [text] });
    let html = body(json!([["See ", { "type": "link", "to": to,
        "text": ["click ", boxed("yellow", "here"), " now"] }, boxed("red", "!")]]));
    let whole =
        "See <a href=\"https://a.example\">click <span class=\"s0\">here</span> now</a><span";
    assert!(html.contains(whole), "{html}");
}

#[test]
fn what_shapes_in_figures_hold_is_there() {
    let html = body(json!([
        { "type": "figure", "caption": ["Form", { "type": "footnote", "content": "below" }], "content": [
            { "type": "rect", "fill": "#eeeeee", "content": ["Terms apply", { "type": "field", "name": "y" },
                ["n", { "type": "footnote", "content": "inside" }]] }] },
        { "type": "figure", "caption": "Mixed", "content": [{ "type": "circle" },
            { "type": "rect", "content": ["Said", { "type": "field", "name": "z" }] }] },
        { "type": "figure", "content": [{ "type": "circle" }, ["Source: ",
            { "type": "link", "to": "https://a.example", "text": "the office" }], { "type": "list", "items": ["x", "y"] }] }
    ]));
    assert!(
        html.contains("aria-label=\"Source: the office; x; y\""),
        "{html}"
    );
    assert!(html.contains("<a href=\"https://a.example\">the office</a>"));
    assert!(html.contains("Terms apply</p>"), "{html}");
    assert_eq!(html.matches("<input").count(), 2);
    assert_eq!(html.matches("role=\"doc-noteref\"").count(), 2);
    assert!(html.contains("aria-label=\"Said\""), "{html}");
    let html = body(json!([{ "type": "figure", "content": [{ "type": "circle" },
        { "type": "code", "text": "rm -rf" }] }]));
    assert!(html.contains("aria-label=\"rm -rf\""), "{html}");
    assert!(!html.contains("Formbelow"));
}

#[test]
fn one_odd_page_does_not_change_the_others() {
    let long = "Black on white, as most of it. ".repeat(20);
    let html = made(
        &json!({ "medu": 1, "page": { "fill": "#0b3d91" }, "content": [
        { "type": "par", "color": "#ffffff", "text": "Cover" },
        { "type": "pagebreak", "page": { "fill": null } },
        long, { "type": "par", "color": "#333333", "text": "grey" }
    ] }),
    )
    .html;
    assert!(html.contains("<p>Cover</p>"), "{html}");
    assert!(!html.contains("#0b3d91") && html.contains("color:#333333"));
    // Nor does tiny text make all the others huge, and it can be read.
    let html = made(&json!({ "medu": 1, "content": ["Normal",
        { "type": "par", "size": "0.2pt", "text": "Tiny text that is longer than the other one" }] }))
    .html;
    assert!(html.contains("font-size:0.6rem"), "{html}");
    assert!(html.contains("font-size:1.375rem"), "{html}");
}

#[test]
fn what_stands_on_every_page_is_there_once() {
    let footer = |text: Value| {
        body_of(&json!({ "medu": 1, "page": { "footer": [text] },
            "content": ["One", { "type": "pagebreak" }, "Two, see Nowhere Ltd"] }))
    };
    let number = json!({ "type": "page_number" });
    let html = footer(json!("IBAN DE02 1203\nBIC BYLADEM1001"));
    assert!(
        html.contains("<footer>\n<p>IBAN DE02 1203<br>BIC BYLADEM1001</p>"),
        "{html}"
    );
    assert!(footer(json!(["Page ", number, ", IBAN DE02"])).contains("IBAN DE02"));
    assert!(!footer(json!(["Page ", number])).contains("<footer>"));
    assert!(!footer(json!("One")).contains("<footer>"));
    // What is only a part of something else is not said there, and only the
    // number of a page counts pages.
    for text in ["Nowhere", "Two", "Version 1", "030 1234"] {
        assert!(footer(json!(text)).contains(text), "{text}");
    }
    let html = body_of(&json!({ "medu": 1, "page": {
        "header": [["ACME Ltd ", { "type": "box", "stroke": "1pt", "content": ["ISO 9001"] }, " Main Street 5"]],
        "footer": ["IBAN DE02 1203", "IBAN DE89 3704", { "type": "grid", "columns": 2, "rows": [["HRB 1",
            [["Page ", number, " of ", { "type": "page_count" }]]]] }] },
        "content": ["One"] }));
    for what in [
        "<p>ACME Ltd <span class=\"s0\">ISO 9001</span> Main Street 5</p>",
        "<p>IBAN DE02 1203</p>\n<p>IBAN DE89 3704</p>",
        "<p>HRB 1</p>",
    ] {
        assert!(html.contains(what), "{what} in {html}");
    }
    assert!(!html.contains("Page"), "{html}");
    // Numbers that are not those of pages count, as do fields and links.
    let two = [
        ["IBAN DE02 · ", "IBAN DE02 · 1"],
        ["DE89 · Page ", "DE89 · Page 1"],
    ];
    for [text, whole] in two {
        assert!(footer(json!([text, number])).contains(whole), "{text}");
    }
    let field = json!({ "type": "field", "name": "sign" });
    for text in [json!([field]), json!(["Page ", number, " ", field])] {
        assert_eq!(footer(text).matches("<input").count(), 1);
    }
    let link = json!({ "type": "link", "to": "https://a.example", "text": "Two" });
    let html = footer(json!([link, ", see Nowhere Ltd"]));
    assert!(
        html.contains("<footer>\n<p><a href=\"https://a.example\">Two</a>, see"),
        "{html}"
    );
    let html = body_of(&json!({ "medu": 1, "page": { "footer": [[link]] }, "content": [[link]] }));
    assert!(!html.contains("<footer>"), "{html}");
    // A heading that runs along is the one that is there with its number.
    let html = body_of(&json!({ "medu": 1, "page": { "header": ["First part"] },
        "styles": { "heading": { "numbering": "1.1" } },
        "content": [{ "type": "heading", "text": "First part" }] }));
    assert!(!html.contains("<header>"), "{html}");
}

#[test]
fn tables_and_lists_run_their_own_way() {
    let html = body(json!(["Most of it runs from left to right, as here.",
        { "type": "table", "lang": "ar", "columns": 2, "rows": [["واحد", "اثنان"]] },
        { "type": "list", "lang": "ar", "items": ["واحد"] }
    ]));
    assert!(html.contains("<table dir=\"rtl\">"), "{html}");
    assert!(html.contains("<ul role=\"list\" dir=\"rtl\">"), "{html}");
}

#[test]
fn columns_and_grids_keep_their_form() {
    let html = made(&json!({ "medu": 1, "content": [
        { "type": "columns", "count": 3, "content": ["One.", "Two.", "Three."] },
        { "type": "grid", "columns": ["2cm", "1fr", "25%"], "row_gutter": "4pt", "header": [["Top", "", ""]], "rows": [
            [{ "type": "cell", "colspan": 2, "fill": "#123456", "color": "#ffffff", "content": ["Wide"] }, "Last"],
            ["a", "b", "c"]
        ] },
        { "type": "stack", "dir": "ltr", "spacing": "1fr", "items": ["Left", "Right"] }
    ] }))
    .html;
    assert!(html.contains("rem 3;column-gap:"), "{html}");
    assert!(html.contains("grid-template-columns:5.154rem minmax(0,1fr) calc(25% + 0rem)"));
    assert!(html.contains("grid-area:2 / 1 / span 1 / span 2;background:#123456"));
    assert!(html.contains("justify-content:space-between"));
    assert_eq!(html.matches("<div class=\"cols ").count(), 1);
    assert_eq!(html.matches("<div class=\"grid wide-only ").count(), 1);
    assert_eq!(html.matches("<div class=\"row ").count(), 1);
    // The order of the text is that of the document.
    let at = |text: &str| {
        html.find(text)
            .unwrap_or_else(|| panic!("{text} is missing"))
    };
    let order = ["One.", "Three.", "Top", "Wide", "Last", ">Left", ">Right"].map(at);
    assert!(order.is_sorted(), "{order:?}");
}

#[test]
fn a_gap_before_words_does_not_part_the_shapes_beside_them() {
    let shape = json!({ "type": "rect", "width": 20, "height": 20, "fill": "red" });
    let html = made(&json!({ "medu": 1, "size": "10pt", "content": [
        { "type": "stack", "dir": "ltr", "items": [shape, shape, "Words"] }] }))
    .html;
    assert!(html.contains("column-gap:0"), "{html}");
    assert_eq!(
        html.matches("padding:0rem 0rem 0rem 1rem").count(),
        1,
        "{html}"
    );
}

#[test]
fn columns_over_pages_are_one_element() {
    let text = "Words that fill the page in two columns. ".repeat(40);
    let html = body_of(&json!({ "medu": 1, "page": { "columns": 2 },
        "content": [text, { "type": "grid", "header": [["Again"]], "rows": vec![[&text]; 12] }, "End."] }));
    assert_eq!(html.matches("class=\"cols long ").count(), 1);
    assert_eq!(html.matches("class=\"grid").count(), 1);
    assert_eq!(html.matches("Again").count(), 1);
}

#[test]
fn shapes_without_text_are_drawn() {
    let shape = json!({ "type": "rect", "width": "2cm", "height": "1cm", "fill": "#ff0000" });
    let html = body(json!([shape, { "type": "divider" }, "Text"]));
    assert_eq!(html.matches("<div class=\"shape\">").count(), 2);
    assert!(html.contains("fill=\"#ff0000\""));
    assert!(html.contains("width:100%;min-height:1px"));
    // Over the page there is no place for it.
    let html = body(json!([{ "type": "place", "content": [shape] }, "Text"]));
    assert!(!html.contains("<svg"), "{html}");
}

#[test]
fn equal_radio_buttons_are_chosen_together() {
    let radio = |value: &str, checked: bool| json!([{ "type": "field", "kind": "radio", "name": "a", "value": value, "checked": checked }, " x"]);
    let html = made(
        &json!({ "medu": 1, "content": [radio("1", false), radio("2", false), radio("1", true)] }),
    )
    .html;
    assert_eq!(html.matches("type=\"radio\"").count(), 2);
    assert_eq!(html.matches("for=\"q0\"").count(), 1);
    let first = html.split("id=\"q0\"").nth(1).unwrap();
    assert!(
        first.split('>').next().unwrap().ends_with("checked"),
        "{html}"
    );
    assert!(html.contains("body:has(#q0:checked) .q0{"));
}

/// Only what is shown again is left out, not what goes on.
#[test]
fn headings_of_tables_are_there_once_and_whole() {
    let lines: Vec<Value> = (0..20).map(|i| json!(format!("Line {i:02}x"))).collect();
    let page = json!({ "width": "8cm", "height": "6cm", "margin": "1cm" });
    let split = json!({ "medu": 1, "page": page, "content": [{ "type": "table", "columns": ["1fr"],
        "rows": [["a"], { "type": "row", "header": 1, "cells": [lines] }] }] });
    let html = body_of(&split);
    for i in 0..20 {
        assert_eq!(html.matches(&format!("Line {i:02}x")).count(), 1, "{i}");
    }
    for kind in ["grid", "table"] {
        let mut rows = vec![json!({ "type": "row", "header": 1, "cells": ["HEADING"] })];
        rows.extend((0..60).map(|i| json!([format!("row {i}")])));
        let doc = json!({ "medu": 1, "page": page,
            "content": [{ "type": kind, "columns": ["1fr"], "rows": rows }] });
        assert_eq!(body_of(&doc).matches("HEADING").count(), 1, "{kind}");
    }
}

#[test]
fn a_break_of_columns_is_one_on_the_web() {
    let doc = json!([{ "type": "columns", "count": 2,
        "content": ["LEFT", { "type": "colbreak" }, "RIGHT"] }]);
    let html = body(doc);
    let at = |t: &str| html.find(t).unwrap_or_else(|| panic!("{t}: {html}"));
    assert!(at("LEFT") < at("class=\"next\"") && at("class=\"next\"") < at("RIGHT"));
}
