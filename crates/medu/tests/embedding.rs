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
