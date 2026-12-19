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
    let html = made(&json!({ "medu": 1, "content": content })).html;
    let from = html.find("<body>\n").unwrap() + 7;
    html[from..html.find("</body>").unwrap()].to_owned()
}

fn tags(html: &str) -> impl Iterator<Item = &str> {
    html.split('<')
        .skip(1)
        .map(|t| t.split('>').next().unwrap())
}

/// All elements end in the order in which they begin, and no paragraph holds
/// a block, which browsers would take apart.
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
        ];
        if block.contains(&name) {
            assert!(!open.contains(&"p"), "<{name}> in a paragraph");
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
        "<ul>",
        "<ol>",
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
    assert!(!html.contains("Top"));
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
