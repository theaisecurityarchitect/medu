//! Runs the command line program the way a caller would.

use std::path::PathBuf;
use std::process::{Command, Output};

fn medu(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_medu"))
        .args(args)
        .output()
        .expect("run medu")
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir.join(name)
}

fn write(name: &str, text: &str) -> String {
    let path = scratch(name);
    std::fs::write(&path, text).expect("write input");
    path.to_string_lossy().into_owned()
}

#[test]
fn render_writes_a_pdf() {
    let input = write("ok.json", r#"{"medu":1,"content":["Hello"]}"#);
    let output = scratch("ok.pdf");
    let out = medu(&["render", &input, "-o", &output.to_string_lossy(), "--json"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json report");
    assert_eq!(report["ok"], true);
    assert_eq!(report["pages"], 1);
    let pdf = std::fs::read(output).expect("pdf");
    assert!(pdf.starts_with(b"%PDF-"));
}

#[test]
fn a_signed_file_is_not_written_over() {
    let input = write("sign.json", r#"{"medu":1,"content":["Hello"]}"#);
    let pdf = scratch("sign.pdf").to_string_lossy().into_owned();
    assert_eq!(medu(&["render", &input, "-o", &pdf]).status.code(), Some(0));
    let key = write("sign-key.pem", "none");
    let output = scratch("signed.pdf");
    let folder = output.parent().unwrap().to_string_lossy().into_owned();
    let output = output.to_string_lossy().into_owned();
    for question in [output.clone(), format!("{folder}/./Signed.pdf")] {
        let out = medu(&[
            "sign",
            &pdf,
            "-o",
            &output,
            "--key",
            &key,
            "--certificates",
            &key,
            "--time-request",
            &question,
        ]);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(2));
        assert!(said.contains("another file than -o"), "{said}");
    }
    // Other names for the same file, and files that are needed.
    #[cfg(unix)]
    {
        let inside = |name: &str| format!("{folder}/{name}");
        for name in ["link.tsq", "hard.pdf", "new-signed.pdf"] {
            let _ = std::fs::remove_file(inside(name));
        }
        std::os::unix::fs::symlink("new-signed.pdf", inside("link.tsq")).unwrap();
        std::fs::hard_link(&pdf, inside("hard.pdf")).unwrap();
        let sign = |output: &str, question: &str| {
            let out = medu(&[
                "sign",
                &pdf,
                "-o",
                output,
                "--key",
                &key,
                "--certificates",
                &input,
                "--time-request",
                question,
            ]);
            assert_eq!(out.status.code(), Some(2), "{output} {question}");
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(said.contains("needs another file than"), "{said}");
        };
        let question = inside("question.tsq");
        sign(&inside("new-signed.pdf"), &inside("link.tsq"));
        for (output, question) in [
            (&output, &inside("hard.pdf")),
            (&key, &question),
            (&input, &question),
            (&output, &key),
            (&output, &input),
        ] {
            sign(output, question);
        }
        assert_eq!(std::fs::read_to_string(&key).unwrap(), "none");
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
    }
    // A missing file needs no long explanation.
    let out = medu(&["render", "/no/such/file.json", "-o", &output]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        said.starts_with("medu: cannot open") && !said.contains("Usage"),
        "{said}"
    );
}

#[test]
fn render_to_standard_output() {
    let input = write("stdout.json", r#"{"medu":1,"content":["Hello"]}"#);
    let out = medu(&["render", &input, "-o", "-"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.starts_with(b"%PDF-"));
}

#[test]
fn check_reports_problems_as_data() {
    let input = write(
        "bad.json",
        r#"{"medu":1,"content":[{"type":"paragraph","txt":"x"}]}"#,
    );
    let out = medu(&["check", &input, "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let text = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    let start = text.iter().position(|b| *b == b'{').expect("json");
    let report: serde_json::Value = serde_json::from_slice(&text[start..]).expect("json report");
    assert_eq!(report["error"], "invalid");
    assert_eq!(report["problems"][0]["path"], "/content/0/txt");
    assert!(
        report["problems"][0]["hint"]
            .as_str()
            .is_some_and(|h| h.contains("text"))
    );
}

#[test]
fn check_accepts_a_valid_document() {
    let input = write("fine.json", r#"{"medu":1,"content":["Hello"]}"#);
    let out = medu(&["check", &input]);
    assert_eq!(out.status.code(), Some(0));
}

/// What only shows once the pages are set is told as well.
#[test]
fn check_gives_the_warnings_of_the_pages() {
    let doc = r#"{"medu":1,"content":[{"type":"paragraph","text":"hidden","color":"white"},["See ",{"type":"ref","to":"x"}]]}"#;
    let input = write("warned.json", doc);
    let out = medu(&["check", &input, "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let seen: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let output = scratch("warned.pdf");
    let made = medu(&["render", &input, "-o", &output.to_string_lossy(), "--json"]);
    let made: serde_json::Value = serde_json::from_slice(&made.stdout).expect("json");
    assert_eq!(seen, made);
    assert_eq!(seen["pages"], 1);
    assert_eq!(seen["warnings"].as_array().map(Vec::len), Some(2));
}

#[test]
fn invalid_documents_write_nothing() {
    let input = write("bad2.json", r#"{"medu":1,"content":[{"type":"nope"}]}"#);
    let output = scratch("never.pdf");
    let _ = std::fs::remove_file(&output);
    let out = medu(&["render", &input, "-o", &output.to_string_lossy()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!output.exists());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("/content/0/type"), "{text}");
}

#[test]
fn schema_is_json() {
    let out = medu(&["schema"]);
    assert_eq!(out.status.code(), Some(0));
    let schema: serde_json::Value = serde_json::from_slice(&out.stdout).expect("schema");
    assert!(schema["$defs"].is_object());
}

#[test]
fn fonts_lists_the_bundled_families() {
    let out = medu(&["fonts"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Libertinus Serif"), "{text}");
}

#[test]
fn wrong_use_ends_with_two() {
    for args in [
        &["frobnicate"][..],
        &["render"][..],
        &["render", "/nonexistent/medu/input.json", "-o", "x.pdf"][..],
        &[][..],
    ] {
        let out = medu(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn a_file_that_is_not_text_is_refused() {
    let path = scratch("binary.json");
    std::fs::write(&path, [0xff, 0xfe, 0x00, 0x80]).expect("write");
    let out = medu(&["check", &path.to_string_lossy()]);
    assert_ne!(out.status.code(), Some(0));
    assert_ne!(out.status.code(), None, "must not crash");
}

#[test]
fn data_fills_a_template() {
    let input = write(
        "template.json",
        r#"{"medu":1,"data":{"name":"nobody"},"content":["Hello {{name}}, {{n | number:2}}"]}"#,
    );
    let data = write("data.json", r#"{"name":"Ada","n":1234.5}"#);
    let out = medu(&["expand", &input, "--data", &data]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let filled: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(filled["content"][0], "Hello Ada, 1,234.50");
    assert!(filled.get("data").is_none());

    let output = scratch("template.pdf");
    let out = medu(&[
        "render",
        &input,
        "--data",
        &data,
        "-o",
        &output.to_string_lossy(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    let bad = write("bad-data.json", "[1, 2");
    let out = medu(&[
        "render",
        &input,
        "--data",
        &bad,
        "-o",
        &output.to_string_lossy(),
    ]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn tables_become_data() {
    let input = write(
        "csv.json",
        r#"{"medu":1,"lang":"de","data":{"currency":"EUR"},"let":{"net":"sum(items.*.Menge * items.*.Preis)"},
        "content":[{"type":"each","in":"items","content":["{{item.Artikel}}"]},"{{net | currency:EUR}}"]}"#,
    );
    let table = write(
        "items.csv",
        "Artikel;Menge;Preis\r\nStift;2;1.234,50\r\n\"A; B\";1;0,50\r\n",
    );
    let named = format!("items={table}");
    let out = medu(&["expand", &input, "--csv", &named, "--decimal", ","]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let filled: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(
        filled["content"],
        serde_json::json!(["Stift", "A; B", "2.469,50\u{a0}\u{20ac}"])
    );
    // An amount that could be read in two ways is never guessed.
    let table = write("unclear.csv", "Artikel;Menge;Preis\nStift;2;1.234\n");
    let unclear = format!("items={table}");
    let out = medu(&["check", &input, "--csv", &unclear]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        said.contains("\"Preis\"") && said.contains("--decimal"),
        "{said}"
    );
    for (mark, total) in [(",", "2.468,00"), (".", "2,47")] {
        let out = medu(&["expand", &input, "--csv", &unclear, "--decimal", mark]);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(total),
            "{out:?}"
        );
    }
    for wrong in [
        &["check", &input, "--csv", &table][..],
        &["check", &input, "--csv", &named, "--decimal", ";"],
        &["check", &input, "--csv", "items=/does/not/exist.csv"],
    ] {
        assert_eq!(medu(wrong).status.code(), Some(2), "{wrong:?}");
    }
}

#[test]
fn files_are_handed_over_by_name() {
    let logo = format!("{}/../medu/tests/data/logo.png", env!("CARGO_MANIFEST_DIR"));
    let input = write(
        "picture.json",
        r#"{"medu":1,"content":[{"type":"image","src":"logo.png"},{"type":"image","src":"brand"}]}"#,
    );
    let output = scratch("picture.pdf");
    let output = output.to_string_lossy();
    let named = format!("brand={logo}");
    let out = medu(&[
        "render", &input, "-o", &output, "--file", &logo, "--file", &named,
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    // Without the files the document cannot be set, and says which is missing.
    let out = medu(&["render", &input, "-o", &output]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("logo.png"));
}

#[test]
fn invoice_writes_only_the_xml() {
    let example = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/e-invoice.json");
    let out = medu(&["invoice", example, "-o", "-"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stdout.starts_with(b"<?xml"));
    let input = write("no-invoice.json", r#"{"medu":1,"content":["Hello"]}"#);
    assert_eq!(medu(&["invoice", &input, "-o", "-"]).status.code(), Some(2));
}

#[test]
fn pages_become_pictures() {
    let input = write(
        "pics.json",
        r#"{"medu":1,"content":["A",{"type":"pagebreak"},"B"]}"#,
    );
    let name = scratch("pics-{0p}-of-{t}.png");
    let out = medu(&[
        "render",
        &input,
        "-o",
        &name.to_string_lossy(),
        "--ppi",
        "20",
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for page in ["pics-1-of-2.png", "pics-2-of-2.png"] {
        let png = std::fs::read(scratch(page)).expect("a page");
        assert!(png.starts_with(b"\x89PNG"));
    }
}

#[test]
fn wrong_picture_options_end_with_two() {
    let input = write("pics-wrong.json", r#"{"medu":1,"content":["A"]}"#);
    let file = scratch("wrong.jpg").to_string_lossy().into_owned();
    let out = medu(&["render", &input, "-o", &file]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("--format"));
    let file = scratch("wrong.png").to_string_lossy().into_owned();
    for ppi in ["0", "-1", "nan", "99999"] {
        let out = medu(&["render", &input, "-o", &file, "--ppi", ppi]);
        assert_eq!(out.status.code(), Some(2), "{ppi}: {out:?}");
    }
    assert!(!scratch("wrong.jpg").exists() && !scratch("wrong.png").exists());
}

#[test]
fn data_stays_text_in_formulas() {
    let input = write(
        "math-data.json",
        r#"{"medu":1,"content":[{"type":"equation","tex":"x = {{unit}}"}]}"#,
    );
    let data = write("math-data.data.json", r#"{"unit":"}\\frac{1"}"#);
    let out = medu(&["render", &input, "--data", &data, "-o", "-"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn templates_themes_and_several_data_files() {
    let list = medu(&["template"]);
    assert_eq!(list.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&list.stdout).contains("invoice "));
    let file = scratch("letter.json").to_string_lossy().into_owned();
    let out = medu(&["template", "letter", "--lang", "de", "-o", &file]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        std::fs::read_to_string(&file)
            .expect("written")
            .contains("Sehr geehrte")
    );
    assert_eq!(medu(&["template", "nothing"]).status.code(), Some(2));
    assert_eq!(
        medu(&["template", "letter", "--lang", "xx"]).status.code(),
        Some(2)
    );

    let doc = write("themed.json", r#"{"medu":1,"content":["{{a}}{{b}}{{c}}"]}"#);
    let house = write("house.json", r#"{"size":"9pt","data":{"a":1,"b":1,"c":1}}"#);
    let one = write("one.json", r#"{"b":2,"c":2}"#);
    let two = write("two.json", r#"{"c":3}"#);
    let list = write("list.json", "[]");
    let out = medu(&[
        "expand", &doc, "--theme", &house, "--data", &one, "--data", &two,
    ]);
    let filled: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(filled["content"][0], "123");
    assert_eq!(filled["size"], "9pt");
    let out = medu(&["check", &doc, "--data", &one, "--data", &list]);
    assert_eq!(out.status.code(), Some(2));
    let out = medu(&["check", &doc, "--theme", &list, "--json"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn documents_cannot_write_to_the_terminal() {
    let bad = write(
        "escape.json",
        "{\"medu\":1,\"content\":[{\"type\":\"paragraph\",\"text\":\"a\",\"x\\u001b[31m\\u202e\\u0007\":1}]}",
    );
    for json in [false, true] {
        let mut args = vec!["check", bad.as_str()];
        args.extend(json.then_some("--json"));
        let out = medu(&args);
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert!(text.contains("[31m"), "{text}");
        assert!(
            !text.contains(|c: char| c != '\n' && (c.is_control() || c == '\u{202e}')),
            "{text:?}"
        );
        if json {
            let said: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert!(said.to_string().contains('\u{202e}'), "{said}");
        }
    }
}

/// The whole schema is too long for many who write documents.
#[test]
fn one_part_has_a_schema_and_an_example_of_its_own() {
    let said = |args: &[&str]| {
        let out = medu(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("text")
    };
    let whole: serde_json::Value = serde_json::from_str(&said(&["schema"])).expect("JSON");
    let names = said(&["example"]);
    let names: Vec<&str> = names.lines().collect();
    for one in whole["$defs"]["Element"]["oneOf"].as_array().expect("list") {
        let kind = one["allOf"][0]["properties"]["type"]["const"].as_str();
        assert!(names.contains(&kind.expect("name")), "{kind:?}");
    }
    for name in names {
        let schema = said(&["schema", name]);
        assert!(schema.len() < 20_000, "{name}: {}", schema.len());
        let schema: serde_json::Value = serde_json::from_str(&schema).expect("JSON");
        assert_eq!(schema["title"], name);
        // What it names is in it.
        for part in schema.to_string().split("\"#/$defs/").skip(1) {
            let part = part.split('"').next().unwrap_or_default();
            assert!(schema["$defs"][part].is_object(), "{name}: {part}");
        }
        let input = write("topic.json", &said(&["example", name]));
        let out = medu(&["check", &input]);
        assert_eq!(out.status.code(), Some(0), "{name}: {out:?}");
        assert!(out.stderr.is_empty(), "{name}: {out:?}");
    }
    for command in ["schema", "example"] {
        let out = medu(&[command, "tabel"]);
        assert_eq!(out.status.code(), Some(2));
        let text = String::from_utf8(out.stderr).expect("text");
        assert!(
            text.contains("did you mean table?") && text.contains("barcode"),
            "{text}"
        );
    }
}

#[test]
fn a_pdf_given_as_document_is_shown_the_way_to_a_picture() {
    let input = write("shown.json", r#"{"medu":1,"content":["Hello"]}"#);
    let pdf = scratch("shown.pdf");
    let pdf = pdf.to_string_lossy();
    assert_eq!(medu(&["render", &input, "-o", &pdf]).status.code(), Some(0));
    let picture = scratch("shown.png");
    let out = medu(&[
        "render",
        &pdf,
        "-o",
        &picture.to_string_lossy(),
        "--pages",
        "1",
    ]);
    assert_eq!(out.status.code(), Some(2));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("is a PDF"), "{said}");
    assert!(!said.contains("Usage:"), "{said}");
    // What the message says to do works.
    let doc = said
        .lines()
        .find(|l| l.starts_with('{'))
        .expect("an example document");
    assert!(said.contains("--file page.pdf='"), "{said}");
    let page = write("show-page.json", doc);
    let file = format!("page.pdf={pdf}");
    let out = medu(&[
        "render",
        &page,
        "--file",
        &file,
        "-o",
        &picture.to_string_lossy(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(std::fs::read(&picture).unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn a_topic_that_is_not_there_is_found_under_its_name() {
    let out = medu(&["example", "formula"]);
    assert_eq!(out.status.code(), Some(2));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("did you mean one of math, equation?"),
        "{said}"
    );
    assert!(!said.contains("Usage:"), "{said}");
}

#[test]
fn a_document_that_speaks_of_pdf_is_no_pdf() {
    let input = write(
        "speaks.json",
        r#"{"medu":1,"content":["A file starts with %PDF-1.7 as its header."]}"#,
    );
    assert_eq!(medu(&["check", &input]).status.code(), Some(0));
}

#[test]
fn data_with_a_mark_of_the_byte_order_is_read() {
    let input = write("bom.json", r#"{"medu":1,"content":["Hello {{ name }}"]}"#);
    let data = scratch("bom-data.json");
    std::fs::write(&data, b"\xef\xbb\xbf{\"name\": \"Ada\"}").unwrap();
    let out = medu(&["check", &input, "--data", &data.to_string_lossy()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn a_document_in_another_encoding_is_no_pdf() {
    let input = scratch("latin1.json");
    std::fs::write(
        &input,
        b"{\"medu\":1,\"content\":[\"Gr\xf6\xdfe %PDF-1.7\"]}",
    )
    .unwrap();
    let out = medu(&["check", &input.to_string_lossy()]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("not UTF-8"), "{said}");
}

#[test]
fn a_text_that_speaks_of_pdf_is_no_pdf() {
    let input = write("notes.md", "# Notes\nA file starts with %PDF-1.7.\n");
    let out = medu(&["check", &input]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!said.contains("is a PDF"), "{said}");
}

#[test]
fn a_pdf_given_to_invoice_is_told_what_invoice_does() {
    let input = write("bill.json", r#"{"medu":1,"content":["Hello"]}"#);
    let pdf = scratch("bill.pdf");
    let pdf = pdf.to_string_lossy();
    assert_eq!(medu(&["render", &input, "-o", &pdf]).status.code(), Some(0));
    let out = medu(&[
        "invoice",
        &pdf,
        "-o",
        &scratch("bill.xml").to_string_lossy(),
    ]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("does not read it out of a PDF"), "{said}");
}
