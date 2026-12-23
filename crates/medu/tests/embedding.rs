//! The calls that docs/EMBEDDING.md shows, so that it cannot drift away.

use medu::{Files, FontBook, Input, Limits, PageFormat, PageOptions};

const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

#[test]
fn a_document_with_data_and_a_file_becomes_bytes() {
    let fonts = FontBook::new();
    let mut files = Files::new();
    assert!(files.insert("logo.png", PNG.to_vec()));
    let limits = Limits::default();
    let data = serde_json::json!({ "name": "Ada" });
    let json = r#"{ "medu": 1, "content": [
        "Hello, {{ name }}.",
        { "type": "image", "src": "logo.png", "alt": "Logo", "width": "1cm" }
    ] }"#;
    let input = Input {
        json,
        data: Some(&data),
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let made = medu::render(&input).unwrap();
    assert!(made.pdf.starts_with(b"%PDF-"));
    assert_eq!(made.pages, 1);
    assert!(medu::render_html(&input).unwrap().html.contains("Ada"));
    assert_eq!(medu::check(&input).unwrap().pages, 1);
    let filled = medu::expand(json, Some(&data), &limits).unwrap();
    assert_eq!(filled["content"][0], "Hello, Ada.");

    let options = PageOptions {
        format: PageFormat::Png { ppi: 36.0 },
        transparent: false,
        pages: vec![(1, 1)],
    };
    let mut seen = Vec::new();
    medu::render_pages(&input, &options, &mut |number, count, bytes| {
        seen.push((number, count, bytes.starts_with(b"\x89PNG")));
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, [(1, 1, true)]);
}

#[test]
fn a_file_that_was_not_handed_over_is_not_found() {
    let fonts = FontBook::new();
    let input = Input {
        json: r#"{ "medu": 1, "content": [{ "type": "image", "src": "/etc/hosts", "alt": "" }] }"#,
        data: None,
        fonts: &fonts,
        files: &Files::new(),
        limits: &Limits::default(),
    };
    assert!(medu::render(&input).is_err());
}

#[test]
fn errors_come_as_json() {
    let fonts = FontBook::new();
    let limits = Limits::default();
    let files = Files::new();
    let input = |json| Input {
        json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let syntax = medu::check(&input("{ \"medu\": 1,")).unwrap_err().to_json();
    assert_eq!(syntax["error"], "syntax");
    assert!(syntax["line"].as_u64().is_some());
    let invalid = medu::check(&input(r#"{ "medu": 1, "content": [{ "type": "tabel" }] }"#))
        .unwrap_err()
        .to_json();
    assert_eq!(invalid["error"], "invalid");
    let first = &invalid["problems"][0];
    assert_eq!(first["path"], "/content/0/type");
    assert!(first["message"].is_string());
}

#[test]
fn schema_and_examples_come_in_pieces() {
    assert!(medu::schema()["$defs"].is_object());
    let topics = medu::topics();
    assert!(topics.contains(&"table"));
    for topic in topics {
        assert!(medu::schema_of(topic).is_some(), "{topic}");
        let example = medu::example(topic).unwrap();
        let checked = medu::parse(&example, &Limits::default());
        assert!(checked.is_ok(), "{topic}: {checked:?}");
    }
    assert!(medu::schema_of("no such thing").is_none());
    assert!(medu::example("no such thing").is_none());
}

#[test]
fn names_people_look_for_lead_to_the_topic() {
    let like = |name| medu::topics_like(name);
    assert_eq!(like("formula")[..2], ["math", "equation"]);
    assert_eq!(like("each"), ["data"]);
    assert_eq!(like("heading-numbering")[0], "heading");
    assert!(like("heading-numbering").contains(&"counter"));
    for name in ["e_invoice", "ZUGFeRD", "Factur-X", "XRechnung"] {
        assert_eq!(like(name)[0], "invoice", "{name}");
    }
    assert_eq!(like("Document"), ["document"]);
    assert_eq!(like("page-break")[0], "pagebreak");
    assert_eq!(like("pictures"), ["image"]);
    assert!(like("").is_empty());
    assert!(like("zzzzzz").is_empty());
    let said = medu::unknown_topic("formula");
    assert!(
        said.contains("did you mean one of math, equation?"),
        "{said}"
    );
    assert!(said.contains("There are: document"));
    let long = "x\u{1b}".repeat(10_000);
    assert!(medu::unknown_topic(&long).len() < 4000);
    assert_eq!(like("signature")[0], "field");
    assert_eq!(like("line-height")[0], "text");
    assert_eq!(like("table-of-contents")[0], "outline");
    assert_eq!(like("use-image"), ["image"]);
    assert_eq!(like("use"), ["data"]);
    let turned = medu::unknown_topic("ab\u{202e}cd\u{2066}");
    assert!(turned.contains("\"abcd\""), "{turned}");
}

#[test]
fn a_style_that_is_not_there_says_where_styles_are_defined() {
    let json = r#"{ "medu": 1, "styles": { "heading": { "size": "14pt" } },
        "content": [{ "type": "paragraph", "style": "note", "text": "x" }] }"#;
    let err = medu::parse(json, &Limits::default()).unwrap_err().to_json();
    let hint = err["problems"][0]["hint"].as_str().unwrap();
    assert!(
        hint.contains(r#""styles":{"note":{"size":"9pt"}}"#),
        "{hint}"
    );
    let long = "n".repeat(50);
    let json = format!(
        r#"{{ "medu": 1, "content": [{{ "type": "paragraph", "style": "{long}", "text": "x" }}] }}"#
    );
    let err = medu::parse(&json, &Limits::default())
        .unwrap_err()
        .to_json();
    let hint = err["problems"][0]["hint"].as_str().unwrap();
    assert!(
        hint.contains(r#""styles":{"<name>":{"size":"9pt"}}"#),
        "{hint}"
    );
    // A style that is there but no object is told once, where it is written.
    let json = r#"{ "medu": 1, "styles": { "note": "9pt" },
        "content": [{ "type": "paragraph", "style": "note", "text": "x" }] }"#;
    let err = medu::parse(json, &Limits::default()).unwrap_err().to_json();
    assert_eq!(err["problems"].as_array().unwrap().len(), 1, "{err}");
}

#[test]
fn a_numbering_that_counts_from_two_is_shown_how_to_count() {
    let fonts = FontBook::new();
    let input = Input {
        json: r#"{ "medu": 1, "content": [{ "type": "heading", "text": "A", "numbering": "2." }] }"#,
        data: None,
        fonts: &fonts,
        files: &Files::new(),
        limits: &Limits::default(),
    };
    let warnings = medu::check(&input).unwrap().warnings;
    assert!(
        warnings
            .iter()
            .any(|w| w.contains(r#"so "1." is the pattern that counts"#)),
        "{warnings:?}"
    );
    // Digits between quotes are words; "'No. 1'" would not count either.
    let input = Input {
        json: r#"{ "medu": 1, "content": [{ "type": "heading", "text": "A", "numbering": "'No. 2'" }] }"#,
        ..input
    };
    let warnings = medu::check(&input).unwrap().warnings;
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("such as 1, a, A, i or I"))
            && !warnings
                .iter()
                .any(|w| w.contains("is the pattern that counts")),
        "{warnings:?}"
    );
}

#[test]
fn names_in_messages_lose_signs_that_hide_or_turn() {
    let json = "{ \"medu\": 1, \"content\": [{ \"type\": \"paragraph\", \"style\": \"a\u{202e}b\u{2028}c\", \"text\": \"x\" }] }";
    let err = medu::parse(json, &Limits::default()).unwrap_err().to_json();
    let message = err["problems"][0]["message"].as_str().unwrap();
    assert!(message.contains("\"abc\""), "{message}");
}

#[test]
fn zeros_in_front_of_a_numbering_stay() {
    let fonts = FontBook::new();
    let input = Input {
        json: r#"{ "medu": 1, "content": [{ "type": "heading", "text": "A", "numbering": "02." }] }"#,
        data: None,
        fonts: &fonts,
        files: &Files::new(),
        limits: &Limits::default(),
    };
    let warnings = medu::check(&input).unwrap().warnings;
    assert!(
        warnings
            .iter()
            .any(|w| w.contains(r#"so "01." is the pattern"#)),
        "{warnings:?}"
    );
}

#[test]
fn a_mark_of_the_byte_order_is_no_content() {
    let json = "\u{feff}{ \"medu\": 1, \"content\": [\"Hello.\"] }";
    assert!(medu::parse(json, &Limits::default()).is_ok());
}

/// The picture above with a digit of a checksum changed.
fn damaged() -> Vec<u8> {
    let mut png = PNG.to_vec();
    let at = png.len() - 13;
    png[at] ^= 1;
    png
}

fn problems(error: medu::Error) -> Vec<(String, String, String)> {
    let json = error.to_json();
    assert_eq!(json["error"], "invalid", "{json}");
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    let all = json["problems"].as_array().unwrap().iter();
    all.map(|p| (text(&p["path"]), text(&p["message"]), text(&p["hint"])))
        .collect()
}

/// What each way to set a document says of it.
fn refused(json: &str, files: &Files, limits: &Limits) -> Vec<medu::Error> {
    let fonts = FontBook::new();
    let input = Input {
        json,
        data: None,
        fonts: &fonts,
        files,
        limits,
    };
    let png = PageOptions {
        format: PageFormat::Png { ppi: 36.0 },
        transparent: false,
        pages: vec![(1, 1)],
    };
    vec![
        medu::render(&input).unwrap_err(),
        medu::check(&input).unwrap_err(),
        medu::render_pages(&input, &png, &mut |_, _, _| Ok(())).unwrap_err(),
    ]
}

#[test]
fn pictures_that_cannot_be_used_are_named_with_their_places() {
    let mut files = Files::new();
    assert!(files.insert("logo.png", PNG.to_vec()));
    assert!(files.insert("broken.png", damaged()));
    assert!(files.insert("notes.txt", b"Hello".to_vec()));
    let json = r#"{ "medu": 1, "content": [
        { "type": "image", "src": "logo.png", "alt": "" },
        { "type": "table", "columns": ["1fr"], "rows": [[{ "type": "image", "src": "lgo.png", "alt": "" }]] },
        { "type": "image", "src": "broken.png", "alt": "" },
        { "type": "image", "src": "notes.txt", "alt": "" },
        { "type": "image", "src": "logo.png", "page": 2, "alt": "" },
        { "type": "image", "src": "broken.png", "alt": "" }
    ] }"#;
    for error in refused(json, &files, &Limits::default()) {
        let all = problems(error);
        let paths: Vec<&str> = all.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/content/1/rows/0/0/src",
                "/content/2/src",
                "/content/3/src",
                "/content/4/page",
                "/content/5/src",
            ]
        );
        assert_eq!(all[0].1, "there is no file named \"lgo.png\"");
        assert!(all[0].2.contains("logo.png"), "{all:?}");
        assert!(all[1].1.contains("broken.png"), "{all:?}");
        assert!(all[1].2.contains("damaged"), "{all:?}");
        assert!(all[2].1.contains("not a PNG"), "{all:?}");
    }
}

#[test]
fn a_picture_that_is_found_damaged_while_the_file_is_written_has_a_place() {
    let mut files = Files::new();
    assert!(files.insert("logo.png", damaged()));
    let json =
        r#"{ "medu": 1, "content": ["Hello", { "type": "image", "src": "logo.png", "alt": "" }] }"#;
    for error in refused(json, &files, &Limits::default()) {
        assert!(!error.to_string().contains(['{', '}']), "{error}");
        let all = problems(error);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].0, "/content/1/src");
        assert!(all[0].1.contains("logo.png") && all[0].1.len() < 200);
        assert!(!all[0].2.is_empty());
    }
    // One within a drawing leads to the drawing.
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><image width="9" height="9" href="data:image/png;base64,{}"/></svg>"#,
        base64(&damaged())
    );
    assert!(files.insert("drawing.svg", svg.into_bytes()));
    let json =
        r#"{ "medu": 1, "content": [{ "type": "image", "src": "drawing.svg", "alt": "" }] }"#;
    for error in refused(json, &files, &Limits::default()) {
        assert_eq!(problems(error)[0].0, "/content/0/src");
    }
}

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let n = three
            .iter()
            .chain([0, 0].iter())
            .take(3)
            .fold(0, |n, b| n << 8 | usize::from(*b));
        for i in 0..4 {
            let sign = SIGNS[n >> (18 - 6 * i) & 63];
            out.push(if i > three.len() { '=' } else { sign.into() });
        }
    }
    out
}

#[test]
fn a_picture_that_is_too_large_has_a_place() {
    let mut files = Files::new();
    assert!(files.insert("logo.png", PNG.to_vec()));
    let limits = Limits {
        max_image_pixels: 0,
        ..Limits::default()
    };
    let json = r#"{ "medu": 1, "content": [{ "type": "image", "src": "logo.png", "alt": "" }] }"#;
    for error in refused(json, &files, &limits) {
        let all = problems(error);
        assert_eq!(all[0].0, "/content/0/src");
        assert!(all[0].1.contains("1 x 1"), "{all:?}");
    }
}

/// The places of the problems, the same for each way to set the document.
fn places(json: &str, files: &Files, limits: &Limits) -> Vec<String> {
    let mut all: Vec<Vec<String>> = refused(json, files, limits)
        .into_iter()
        .map(|e| problems(e).into_iter().map(|p| p.0).collect())
        .collect();
    let first = all.remove(0);
    assert!(all.iter().all(|a| *a == first), "{first:?} {all:?}");
    first
}

#[test]
fn every_picture_that_is_too_large_is_named_and_the_others_as_well() {
    let mut files = Files::new();
    let logo = include_bytes!("data/logo.png");
    assert!(files.insert("big.png", logo.to_vec()));
    assert!(files.insert("big has no page.png", logo.to_vec()));
    let limits = Limits {
        max_image_pixels: 500,
        ..Limits::default()
    };
    let json = r#"{ "medu": 1, "content": [
        { "type": "image", "src": "big.png", "alt": "" },
        { "type": "image", "src": "big has no page.png", "alt": "" },
        { "type": "image", "src": "nope.png", "alt": "" } ] }"#;
    assert_eq!(
        places(json, &files, &limits),
        ["/content/0/src", "/content/1/src", "/content/2/src"]
    );
    // All together are too much: only the one where it was reached is named.
    let limits = Limits {
        max_total_image_pixels: 14_400,
        ..Limits::default()
    };
    let json = r#"{ "medu": 1, "content": [
        { "type": "image", "src": "big.png", "alt": "" },
        { "type": "image", "src": "big.png", "alt": "" },
        { "type": "image", "src": "big has no page.png", "alt": "" },
        { "type": "image", "src": "big has no page.png", "alt": "" } ] }"#;
    assert_eq!(places(json, &files, &limits), ["/content/2/src"]);
}

#[test]
fn pictures_that_are_not_used_are_not_blamed() {
    let mut files = Files::new();
    assert!(files.insert("big.png", include_bytes!("data/logo.png").to_vec()));
    assert!(files.insert("broken.png", damaged()));
    let limits = Limits {
        max_image_pixels: 500,
        ..Limits::default()
    };
    let json = r#"{ "medu": 1, "content": [
        { "type": "redact", "content": [{ "type": "image", "src": "secret.png", "alt": "" }] },
        { "type": "redact", "content": [{ "type": "image", "src": "big.png", "alt": "" }] },
        { "type": "choose", "options": ["short", [{ "type": "image", "src": "big.png", "alt": "" }]] },
        { "type": "image", "src": "broken.png", "alt": "" } ] }"#;
    assert_eq!(places(json, &files, &limits), ["/content/3/src"]);
    let missing = json.replace("broken.png", "nope.png");
    assert_eq!(places(&missing, &files, &limits), ["/content/3/src"]);
    // One that is chosen is named.
    let json = r#"{ "medu": 1, "content": [
        { "type": "choose", "options": [[{ "type": "image", "src": "nope.png", "alt": "" }], "short"] } ] }"#;
    assert_eq!(
        places(json, &files, &limits),
        ["/content/0/options/0/0/src"]
    );
}

#[test]
fn a_file_that_is_missing_elsewhere_is_no_picture() {
    let mut files = Files::new();
    assert!(files.insert("broken.png", damaged()));
    let fonts = FontBook::new();
    let input = Input {
        json: r#"{ "medu": 1,
            "pdf": { "attachments": [{ "file": "the picture cannot be read.txt" }] },
            "content": [{ "type": "choose", "options": ["short", [{ "type": "image", "src": "broken.png", "alt": "" }]] }] }"#,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &Limits::default(),
    };
    let error = medu::render(&input).unwrap_err().to_string();
    assert!(error.contains("the picture cannot be read.txt"), "{error}");
    assert!(!error.contains("/content/"), "{error}");
}

#[test]
fn damage_in_drawings_is_told_the_same_way_each_time() {
    let mut files = Files::new();
    let one = base64(&damaged());
    let mut other = damaged();
    // Another file with the same fault.
    other.extend_from_slice(b"more");
    let other = base64(&other);
    let svg = |pictures: &[&String]| {
        let all: String = pictures
            .iter()
            .map(|p| format!(r#"<image width="9" height="9" href="data:image/png;base64,{p}"/>"#))
            .collect();
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{all}</svg>"#)
    };
    assert!(files.insert("both.svg", svg(&[&one, &other]).into_bytes()));
    assert!(files.insert("one.svg", svg(&[&one]).into_bytes()));
    let json = format!(
        r#"{{ "medu": 1, "content": [
        {{ "type": "image", "src": "both.svg", "alt": "" }},
        {{ "type": "image", "src": "one.svg", "alt": "" }},
        {{ "type": "image", "src": "data:image/png;base64,{other}", "alt": "" }} ] }}"#
    );
    let first = refused(&json, &files, &Limits::default()).remove(0);
    let first = problems(first);
    let paths: Vec<&str> = first.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(
        paths,
        ["/content/0/src", "/content/1/src", "/content/2/src"]
    );
    for _ in 0..8 {
        for error in refused(&json, &files, &Limits::default()) {
            assert_eq!(problems(error), first);
        }
    }
}

#[test]
fn many_missing_pictures_are_counted() {
    let one = r#"{ "type": "image", "src": "nope.png", "alt": "" }"#;
    let json = format!(
        r#"{{ "medu": 1, "content": [{}] }}"#,
        vec![one; 150].join(",")
    );
    for error in refused(&json, &Files::new(), &Limits::default()) {
        let all = problems(error);
        assert_eq!(all.len(), 101);
        assert_eq!(all[100].1, "50 more problems are not shown");
    }
}

#[test]
fn a_damaged_picture_takes_no_blame_for_others() {
    let fonts = FontBook::new();
    let mut files = Files::new();
    assert!(files.insert("broken.png", damaged()));
    let limits = Limits {
        max_pages: 1,
        ..Limits::default()
    };
    let json = r#"{ "medu": 1, "content": ["a", { "type": "pagebreak" }, "b", { "type": "pagebreak" },
        { "type": "image", "src": "broken.png", "alt": "" }] }"#;
    let input = |json, limits| Input {
        json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits,
    };
    let error = medu::render(&input(json, &limits)).unwrap_err().to_json();
    assert_eq!(error["error"], "layout", "{error}");
    // What the caller says while pages are handed over stays as it is.
    let limits = Limits::default();
    let options = PageOptions {
        format: PageFormat::Png { ppi: 36.0 },
        transparent: false,
        pages: vec![(1, 1)],
    };
    let mut take = |_, _, _| Err("the picture cannot be read by the caller".to_owned());
    let error = medu::render_pages(&input(json, &limits), &options, &mut take).unwrap_err();
    assert_eq!(error.to_json()["error"], "output", "{error}");
}

#[test]
fn parts_say_what_they_are() {
    let parts = medu::parts();
    assert_eq!(parts.len(), medu::topics().len());
    assert!(parts.contains(&("image", "A picture.")));
}

#[cfg(feature = "bundled-fonts")]
#[test]
fn the_font_for_formulas_can_be_lent() {
    let font = include_bytes!("../fonts/NewCMMath-Regular.otf");
    assert!(medu::font::math() == font);
}

fn checked(json: &str) -> Result<Vec<String>, medu::Error> {
    let fonts = FontBook::new();
    let input = Input {
        json,
        data: None,
        fonts: &fonts,
        files: &Files::new(),
        limits: &Limits::default(),
    };
    medu::check(&input).map(|made| made.warnings)
}

#[test]
fn cells_that_no_column_is_left_for_are_refused() {
    let table = |rest: &str| {
        checked(&format!(
            r#"{{ "medu": 1, "content": ["a", {{ "type": "table", {rest} }}] }}"#
        ))
    };
    for (rest, path, words) in [
        (
            r#""columns": 2, "rows": [["1", "2"], ["1", "2", "3"]]"#,
            "/content/1/rows/1",
            "this row has 3 cells, but the table has 2 columns",
        ),
        (
            r#""columns": 1, "header": [["1", "2"]], "rows": [["1"]]"#,
            "/content/1/header/0",
            "this row has 2 cells, but the table has 1 column",
        ),
        (
            r#""rows": [[{ "type": "cell", "rowspan": 2, "content": "1" }, "2"], ["3", "4"]]"#,
            "/content/1/rows/1",
            "2 columns, 1 of them taken by cells from rows above",
        ),
        (
            r#""columns": 2, "rows": [[{ "type": "cell", "column": 3, "content": "1" }]]"#,
            "/content/1/rows/0",
            "for column 3",
        ),
    ] {
        let all = problems(table(rest).unwrap_err());
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].0, path);
        assert!(all[0].1.contains(words), "{all:?}");
        assert!(!all[0].2.is_empty());
    }
    for rest in [
        r#""columns": 2, "rows": [["1", "2"], ["1"]]"#,
        r#""columns": 2, "rows": [[{ "type": "cell", "colspan": 2, "content": "1" }], ["1", "2"]]"#,
        r#""columns": 2, "rows": [[{ "type": "cell", "rowspan": 2, "content": "1" }, "2"], ["3"], ["4", "5"]]"#,
        r#""rows": [["1"], ["1", "2", "3"]]"#,
    ] {
        assert_eq!(table(rest).unwrap(), Vec::<String>::new(), "{rest}");
    }
    // A cell of the header ends with it.
    let rest = r#""columns": 2, "header": [[{ "type": "cell", "rowspan": 5, "content": "1" }, "2"]], "rows": [["4", "5"]]"#;
    assert!(table(rest).unwrap()[0].contains("made smaller"));
}

#[test]
fn a_row_in_place_of_rows_is_explained_once() {
    let json = r#"{ "medu": 1, "content": [
        { "type": "table", "header": ["A", "B"], "rows": [["1", "2"]] },
        { "type": "table", "rows": ["A", 2] } ] }"#;
    let all = problems(checked(json).unwrap_err());
    let paths: Vec<&str> = all.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(paths, ["/content/0/header", "/content/1/rows"]);
    assert!(all[0].1.contains("\"header\" is a list of rows"));
    assert!(all[0].2.contains(r#"[["A","B"]]"#), "{all:?}");
}

#[test]
fn markdown_is_noticed_with_its_place() {
    let json = r##"{ "medu": 1, "content": ["# Titel", "gut", ["Das ist ", "**fett**"],
        { "type": "table", "rows": [["**a**", "b"]] },
        { "type": "code", "text": "# a **b**" } ] }"##;
    let all = checked(json).unwrap();
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all[0].contains("/content/0 ") && all[0].contains("\"heading\""));
    assert!(all[1].contains("/content/2/1 (and at 1 more place)") && all[1].contains("\"strong\""));
}

#[test]
fn warnings_say_what_to_do() {
    let table = |more: &str| {
        let word = "Donaudampfschifffahrtsgesellschaftskapitän";
        let row = vec![format!("\"{word}\""); 6].join(",");
        format!(
            r#"{{ "medu": 1, "lang": "de", "content": [{{ "type": "table", "columns": 6, "rows": [[{row}]]{more} }}] }}"#
        )
    };
    let all = checked(&table("")).unwrap();
    assert!(all[0].contains("\"hyphenate\": true"), "{all:?}");
    // What it says helps.
    assert_eq!(
        checked(&table(r#", "hyphenate": true"#)).unwrap(),
        Vec::<String>::new()
    );
    let number = r#"{ "medu": 1, "content": [{ "type": "table", "columns": [30], "rows": [["12345678901234567890"]] }] }"#;
    let all = checked(number).unwrap();
    assert!(
        all[0].contains("wider") && !all[0].contains("hyphenate"),
        "{all:?}"
    );
}

#[test]
fn letters_after_missing_ones_are_found_in_other_fonts() {
    let all = checked(r#"{ "medu": 1, "content": ["日☃日本☃"] }"#).unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].contains("\"日\"") && all[0].contains("\"本\"") && !all[0].contains('☃'));
}

#[cfg(feature = "bundled-fonts")]
#[test]
fn letters_beside_missing_ones_are_found_from_right_to_left() {
    // Whether there are as many empty boxes as letters that no font has: the
    // three letters are other shapes than the box of the first one.
    let svg = |text: &str| {
        let json = format!(r#"{{ "medu": 1, "dir": "rtl", "content": ["{text}"] }}"#);
        let fonts = FontBook::new();
        let input = Input {
            json: &json,
            data: None,
            fonts: &fonts,
            files: &Files::new(),
            limits: &Limits::default(),
        };
        let options = PageOptions {
            format: PageFormat::Svg,
            ..PageOptions::default()
        };
        let mut page = String::new();
        let made = medu::render_pages(&input, &options, &mut |_, _, file| {
            page = String::from_utf8(file).unwrap();
            Ok(())
        });
        (page, made.unwrap().warnings)
    };
    let shapes = |svg: &str| -> std::collections::BTreeSet<String> {
        svg.split(" d=\"")
            .skip(1)
            .map(|d| d.split('"').next().unwrap().to_owned())
            .collect()
    };
    let (known, none) = svg("\u{628}\u{62a}");
    assert!(none.is_empty(), "{none:?}");
    for text in [
        "\u{710} \u{628}\u{62a}",
        "\u{710}\u{628}\u{62a}",
        "\u{628}\u{62a}\u{710}",
    ] {
        let (all, warnings) = svg(text);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("U+0710") && !warnings[0].contains("U+0628"));
        assert!(shapes(&all).len() > shapes(&known).len(), "{text}");
        if text.contains(' ') {
            assert!(shapes(&all).is_superset(&shapes(&known)));
        }
    }
}

#[cfg(feature = "bundled-fonts")]
#[test]
fn a_mark_on_a_missing_letter_is_still_found() {
    let all = checked(r#"{ "medu": 1, "dir": "rtl", "content": ["\u0628\u062a\u08a0\u064e"] }"#);
    let all = all.unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(
        all[0].contains("U+08A0") && !all[0].contains("U+064E"),
        "{all:?}"
    );
}

#[test]
fn missing_letters_are_told_however_many_warnings_there_are() {
    let rows: Vec<String> = (0..60)
        .map(|i| format!("[\"{i}Donaudampfschifffahrtsgesellschaft\"]"))
        .collect();
    let json = format!(
        r#"{{ "medu": 1, "content": ["日", {{ "type": "table", "columns": [20], "rows": [{}] }}] }}"#,
        rows.join(",")
    );
    let all = checked(&json).unwrap();
    assert!(all.iter().any(|w| w.contains("\"日\"")), "{all:?}");

    let many: String = (0x4e00..0x4e00 + 1500).filter_map(char::from_u32).collect();
    let all = checked(&format!(r#"{{ "medu": 1, "content": ["{many}"] }}"#)).unwrap();
    assert!(all[0].contains("and at least 988 more"), "{all:?}");
    // What is not printed is not missing.
    let json = r#"{ "medu": 1, "content": [{ "type": "choose", "width": 50, "height": 20,
        "options": ["日日日日日日日日日日日日日日日日日日", "ok"] }] }"#;
    assert_eq!(checked(json).unwrap(), Vec::<String>::new());
}

#[test]
fn hints_help_and_stay_short() {
    let table = |rest: &str| {
        checked(&format!(
            r#"{{ "medu": 1, "content": [{{ "type": "table", {rest} }}] }}"#
        ))
    };
    let hint = |rest: &str| {
        let all = problems(table(rest).unwrap_err());
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].2.clone()
    };
    let ones = vec!["1"; 5000].join(",");
    let long = hint(&format!(r#""header": [{ones}], "rows": [["a"]]"#));
    assert!(long.len() < 100, "{long}");
    // A list with other cells than words is one row as well.
    for row in [
        r#"["A", { "type": "cell", "content": "x" }]"#,
        r#"["A", null]"#,
    ] {
        assert!(hint(&format!(r#""header": {row}, "rows": [["a", "b"]]"#)).contains("for one row"));
    }
    let wide = vec!["\"a\""; 1001].join(",");
    assert!(hint(&format!(r#""rows": [[{wide}]]"#)).contains("at most 1000 columns"));
    let taken = r#""rows": [[{ "type": "cell", "rowspan": 2, "content": "a" }, "b"],
        ["c", "d", { "type": "cell", "column": 2, "content": "e" }]]"#;
    assert!(!hint(taken).contains("\"columns\":"));
    // A row is told along with a fault in one of its cells.
    let inner = r#""columns": 1, "rows": [["a", "b"], [{ "type": "table", "columns": 1, "rows": [["1", "2"]] }]]"#;
    assert_eq!(problems(table(inner).unwrap_err()).len(), 2);

    // Where a row, a cell or a column could not be read, none is blamed for it.
    for rest in [
        r#""columns": ["bad", 50], "rows": [["a", "b"]]"#,
        r#""columns": 1, "rows": [["a"], "x", ["a", "b"]]"#,
        r#""columns": 2, "rows": [[{ "type": "cell", "rowspan": 5, "content": "a" }, "b"],
            { "type": "rwo", "header": 1, "cells": ["g", "h"] }, ["d", "e"]]"#,
        r#""columns": 1, "rows": [["a", { "type": "cell", "colum": 1, "content": "b" }]]"#,
    ] {
        let all = problems(table(rest).unwrap_err());
        assert!(all.iter().all(|p| !p.1.contains("this row has")), "{all:?}");
    }

    // Neither an address nor code is divided because a table says so.
    for cell in [
        r#""https://example.com/documentation/information""#,
        r#"[{ "type": "code", "text": "documentationinformation" }]"#,
    ] {
        let all = table(&format!(r#""columns": [40], "rows": [[{cell}]]"#)).unwrap();
        assert!(
            all[0].contains("wider") && !all[0].contains("hyphenate"),
            "{all:?}"
        );
    }
}

#[test]
fn rows_of_all_tables_are_looked_at() {
    let json = r#"{ "medu": 1, "content": [
        { "type": "table", "columns": 1, "rows": [["1", "2"], ["1"], ["1", "2"]] },
        { "type": "nothing" },
        { "type": "table", "rows": [[{ "type": "cell", "rowspan": 2, "content": "a" }, "b"], ["c", "d"]] } ] }"#;
    let all = problems(checked(json).unwrap_err());
    let paths: Vec<&str> = all.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/content/0/rows/0",
            "/content/0/rows/2",
            "/content/1/type",
            "/content/2/rows/1"
        ]
    );
    assert!(all[3].2.contains("\"columns\": 3"), "{all:?}");
}

#[cfg(feature = "bundled-fonts")]
#[test]
fn missing_fonts_and_letters_say_which_fonts_there_are() {
    let all =
        checked(r#"{ "medu": 1, "font": "Comic Sans MS", "content": ["これは日本語の一行です。あいうえお"] }"#)
            .unwrap();
    let of = |start: &str| all.iter().find(|w| w.starts_with(start)).unwrap();
    for found in [
        of("the font \"Comic Sans MS\" is not available"),
        of("no font has a glyph for "),
    ] {
        assert!(found.contains("\"Libertinus Serif\"") && found.contains("font file"));
    }
    assert!(of("no font has").contains("more; "), "{all:?}");
    let count = all.iter().filter(|w| w.starts_with("no font has")).count();
    assert_eq!(count, 1);
}

#[test]
fn names_that_can_mean_one_thing_only_are_understood_with_a_note() {
    let doc = |content: &str| medu::parse(content, &Limits::default());
    let both = |written: &str, meant: &str, words: &str| {
        let whole = |c: &str| format!(r#"{{ "medu": 1, "content": ["a", {c}] }}"#);
        let (written, meant) = (whole(written), whole(meant));
        assert_eq!(doc(&written).unwrap(), doc(&meant).unwrap());
        assert_eq!(checked(&meant).unwrap(), Vec::<String>::new());
        let all = checked(&written).unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        assert!(
            all[0].starts_with("at /content/1") && all[0].contains(words),
            "{all:?}"
        );
    };
    let space = r#"{ "type": "space", "amount": "1cm" }"#;
    both(r#"{ "type": "space", "size": "1cm" }"#, space, "\"amount\"");
    both(
        r#"{ "type": "space", "height": "1cm" }"#,
        space,
        "\"amount\"",
    );
    let chart = |form: &str| {
        format!(
            r#"{{ {form}, "alt": "x", "labels": ["A"], "series": [{{ "name": "s", "values": [1] }}] }}"#
        )
    };
    both(
        &chart(r#""type": "bar""#),
        &chart(r#""type": "chart", "kind": "bar""#),
        "\"kind\"",
    );
    // A style that says an amount is no second name on the element.
    let json = r#"{ "medu": 1, "styles": { "space": { "amount": 5 } },
        "content": ["a", { "type": "space", "size": "1cm" }] }"#;
    assert_eq!(checked(json).unwrap().len(), 1);
    assert_eq!(
        doc(json).unwrap().content,
        doc(&json.replace("size", "amount")).unwrap().content
    );
    // A line is a chart only with numbers.
    let line = r#"{ "medu": 1, "content": [{ "type": "line", "length": "1cm" }] }"#;
    assert_eq!(checked(line).unwrap(), Vec::<String>::new());
    // What could mean two things is a problem as before, and a wrong value
    // is told where it stands.
    for (space, path) in [
        (r#""size": 1, "height": 2"#, "/content/0/height"),
        (r#""size": 1, "amount": 2"#, "/content/0/size"),
        (r#""size": "big""#, "/content/0/size"),
    ] {
        let json = format!(r#"{{ "medu": 1, "content": [{{ "type": "space", {space} }}] }}"#);
        let all = problems(checked(&json).unwrap_err());
        assert!(all.iter().any(|p| p.0 == path), "{all:?}");
    }
}

#[test]
fn a_word_before_a_reference_that_prints_it_too_is_noticed() {
    let with = |before: &str, more: &str| {
        checked(&format!(
            r#"{{ "medu": 1, "content": [{{ "type": "equation", "label": "e", "tex": "a = b" }},
                ["{before}", {{ "type": "ref", "to": "e"{more} }}, "."]] }}"#
        ))
        .unwrap()
    };
    for before in ["See Equation ", "equation", "Equations "] {
        let all = with(before, "");
        assert_eq!(all.len(), 1, "{all:?}");
        assert!(all[0].contains("printed twice"), "{all:?}");
    }
    assert!(with("See ", "").is_empty() && with("Preequation ", "").is_empty());
    assert!(with("as ", r#", "supplement": "A""#).is_empty());
    let long = "x".repeat(5000);
    let all = with(&long, &format!(r#", "supplement": "{long}""#));
    assert!(all.iter().all(|w| w.len() < 1000), "{all:?}");
    let title = r#"{ "medu": 1, "content": [{ "type": "heading", "label": "h", "text": "Medu\u00a0Pro" },
        ["All on Medu ", { "type": "ref", "to": "h" }]] }"#;
    assert_eq!(checked(title).unwrap(), Vec::<String>::new());
    let chinese = r#"{ "medu": 1, "lang": "zh", "content": [
        { "type": "figure", "label": "f", "caption": "x", "content": { "type": "rect", "width": 9, "height": 9, "fill": "red" } },
        ["如图", { "type": "ref", "to": "f" }]] }"#;
    let all = checked(chinese).unwrap();
    assert!(all.iter().any(|w| w.contains("printed twice")), "{all:?}");
    assert!(with("Equation ", r#", "supplement": """#).is_empty());
}
