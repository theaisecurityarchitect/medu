//! Files with passwords.
#![cfg(all(
    feature = "bundled-fonts",
    feature = "encryption",
    feature = "pdf-pages"
))]

use hayro_interpret::hayro_syntax::Pdf;
use medu::{FontBook, Limits};
use serde_json::{Value, json};

fn render(doc: &Value) -> Result<Vec<u8>, String> {
    medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
        .map(|made| made.pdf)
        .map_err(|e| e.to_string())
}

fn doc(pdf: Value) -> Value {
    json!({ "medu": 1, "info": { "title": "SECRET (title) \\ ä", "author": "SECRET" }, "pdf": pdf,
        "lang": "en",
        "content": [
            { "type": "heading", "text": "SECRET heading" },
            "SECRET words",
            { "type": "field", "name": "SECRET", "value": "SECRET", "description": "SECRET" },
            [{ "type": "field", "kind": "radio", "name": "r", "value": "SECRET", "checked": true },
             { "type": "field", "kind": "checkbox", "name": "c", "value": "SECRET" }],
            { "type": "heading", "text": "Größe", "label": "g" }, { "type": "ref", "to": "g" },
            { "type": "link", "to": "https://example.org/SECRET", "text": "link" }
        ] })
}

/// The content of the first page, if the file opens.
fn content(file: &[u8], password: &str) -> Option<Vec<u8>> {
    let pdf = Pdf::new_with_password(file.to_vec(), password).ok()?;
    let page = pdf.pages().first()?;
    page.page_stream().map(<[u8]>::to_vec)
}

fn has(file: &[u8], part: &str) -> bool {
    file.windows(part.len()).any(|w| w == part.as_bytes())
}

#[test]
fn encrypted_files_open_with_their_password() {
    let plain = content(&render(&doc(json!({}))).unwrap(), "").unwrap();
    for version in ["1.7", "2.0"] {
        // 127 bytes is the longest there is.
        for password in ["a", "Größe & Maß 7", &"x".repeat(127)] {
            let file = render(&doc(json!({ "version": version,
                "encryption": { "password": password, "owner_password": "owner" } })))
            .unwrap();
            assert_eq!(content(&file, password), Some(plain.clone()));
            assert_eq!(content(&file, "owner"), Some(plain.clone()));
            assert_eq!(content(&file, "wrong"), None);
            assert_eq!(content(&file, ""), None);
            assert!(has(
                &file,
                if version == "1.7" {
                    "%PDF-1.7"
                } else {
                    "%PDF-2.0"
                }
            ));
        }
    }
    // Without a password everybody can open it, but not change it.
    let file = render(&doc(
        json!({ "encryption": { "allow": ["print", "copy"] } }),
    ))
    .unwrap();
    assert_eq!(content(&file, ""), Some(plain));
    // 4 + 2048 to print, 16 to copy, 512 to read aloud, and bits that mean nothing.
    assert!(has(&file, &format!("/P {}/CF", -4096 + 192 + 2068 + 512)));
}

#[test]
fn nothing_readable_is_left_in_an_encrypted_file() {
    let set = doc(json!({ "encryption": { "password": "open me" },
        "attachments": [{ "file": "data:text/plain;base64,U0VDUkVU", "name": "SECRET.txt" }] }));
    let file = render(&set).unwrap();
    for word in [
        "/Widths",
        "/DW",
        "/FontDescriptor",
        "/Kids",
        "SECRET",
        "open me",
        "example.org",
        "<FEFF",
        "pdf:Producer",
    ] {
        assert!(!has(&file, word), "{word}");
    }
    // The number of the file tells nothing: without a password it is a sum
    // over what the file says, by which guesses could be tried.
    let id = |file: &[u8]| {
        let at = file.windows(3).rposition(|w| w == b"/ID").unwrap();
        file[at..at + 70].to_vec()
    };
    let same = render(&doc(json!({}))).unwrap();
    assert_eq!(id(&same), id(&render(&doc(json!({}))).unwrap()));
    assert_ne!(id(&file), id(&render(&set).unwrap()));
    // Each time with other keys.
    assert_ne!(file, render(&set).unwrap());
}

#[test]
fn mistakes_with_passwords_are_explained() {
    for (pdf, why) in [
        (json!({ "encryption": {} }), "needs a \"password\""),
        (
            json!({ "encryption": { "password": "x" }, "standard": "a-2b" }),
            "must not be encrypted",
        ),
        (
            json!({ "encryption": { "password": "x" }, "version": "1.4" }),
            "1.7 or 2.0",
        ),
        (json!({ "encryption": { "password": "" } }), "empty"),
        (
            json!({ "encryption": { "password": "hidden-one".repeat(13) } }),
            "127 bytes",
        ),
        (
            json!({ "encryption": { "password": "hidden-one\u{301}" } }),
            "not every program",
        ),
        (
            json!({ "encryption": { "password": "hidden-one", "owner_password": "hidden-one" } }),
            "two different",
        ),
    ] {
        let message = render(&doc(pdf)).unwrap_err();
        assert!(message.contains(why), "{message}");
        assert!(!message.contains("hidden-one"), "{message}");
    }
    // What is for everybody may be read aloud in any case.
    let spoken = doc(json!({ "encryption": { "allow": [] }, "standard": "ua-1" }));
    assert!(has(&render(&spoken).unwrap(), "/Encrypt"));
}
