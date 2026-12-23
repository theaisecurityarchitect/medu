//! Checks of the foundation: the format, its errors, the limits and that
//! output can be repeated.

use std::time::Duration;

use medu::font::FontBook;
use medu::frame::{Frame, Item};
use medu::{Error, Limits};

fn problems(json: &str) -> Vec<(String, String, Option<String>)> {
    match medu::parse(json, &Limits::default()) {
        Err(Error::Invalid(list)) => list
            .into_iter()
            .map(|p| (p.path, p.message, p.hint))
            .collect(),
        other => panic!("expected problems, got {other:?}"),
    }
}

fn text_of(frame: &Frame, out: &mut String) {
    for (_, item) in &frame.items {
        match item {
            Item::Text(run) => out.push_str(&run.text),
            Item::Group(group) => text_of(&group.frame, out),
            _ => {}
        }
    }
}

fn page_texts(json: &str) -> Vec<String> {
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid document");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    layout
        .pages
        .iter()
        .map(|page| {
            let mut s = String::new();
            text_of(&page.frame, &mut s);
            s
        })
        .collect()
}

fn example(name: &str) -> String {
    let path = format!("{}/../../examples/{name}.json", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).expect("example file")
}

#[test]
fn smallest_document() {
    let out = medu::render_pdf(
        r#"{"medu":1,"content":["Hello"]}"#,
        &FontBook::new(),
        &Limits::default(),
    )
    .expect("render");
    assert_eq!(out.pages, 1);
    assert!(out.pdf.starts_with(b"%PDF-"));
    assert!(out.warnings.is_empty());
}

#[test]
fn version_is_required_and_checked() {
    // What has content is meant as a document of this version.
    let out = medu::render_pdf(r#"{"content":["x"]}"#, &FontBook::new(), &Limits::default());
    let warnings = out.unwrap().warnings;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("write \"medu\": 1"), "{warnings:?}");
    let p = problems(r#"{"rows":["x"]}"#);
    assert!(p.iter().any(|(_, m, _)| m.contains("version")), "{p:?}");
    let p = problems(r#"{"medu":2,"content":["x"]}"#);
    assert_eq!(p[0].0, "/medu");
}

#[test]
fn syntax_errors_have_a_position() {
    match medu::parse("{\"medu\":1,\n\"content\":[", &Limits::default()) {
        Err(Error::Syntax { line, .. }) => assert_eq!(line, 2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn errors_name_the_path_and_suggest() {
    let p = problems(
        r#"{"medu":1,"page":{"margn":1},"content":[
            {"type":"hedding","text":"x"},
            {"type":"paragraph","txt":"a","size":"12 pts","color":"blu"}
        ]}"#,
    );
    let find = |path: &str| {
        p.iter()
            .find(|(at, _, _)| at == path)
            .unwrap_or_else(|| panic!("no problem at {path}: {p:?}"))
    };
    let all = |path: &str| {
        let (_, m, h) = find(path);
        format!("{m} {}", h.clone().unwrap_or_default())
    };
    assert!(all("/content/0/type").contains("heading"));
    assert!(all("/content/1/txt").contains("\"text\""));
    assert!(all("/content/1/color").contains("blue"));
    assert!(all("/content/1/size").contains("pts"));
    assert!(all("/page/margn").contains("margin"));
    // All problems at once, not only the first.
    assert_eq!(p.len(), 5);
}

#[test]
fn problems_are_capped() {
    let items: Vec<String> = (0..500).map(|_| r#"{"type":"nope"}"#.to_owned()).collect();
    let json = format!(r#"{{"medu":1,"content":[{}]}}"#, items.join(","));
    assert!(problems(&json).len() <= 101);
}

#[test]
fn error_as_json() {
    let err = medu::parse(
        r#"{"medu":1,"content":[{"type":"nope"}]}"#,
        &Limits::default(),
    )
    .expect_err("invalid");
    let v = err.to_json();
    assert_eq!(v["error"], "invalid");
    assert_eq!(v["problems"][0]["path"], "/content/0/type");
}

#[test]
fn schema_describes_the_format() {
    let schema = medu::schema();
    let text = schema.to_string();
    assert!(schema["$schema"].is_string());
    for word in [
        "paragraph",
        "heading",
        "table",
        "columns",
        "margin",
        "justify",
    ] {
        assert!(text.contains(word), "schema lacks {word}");
    }
    // The schema is the same every time.
    assert_eq!(text, medu::schema().to_string());
}

#[test]
fn keys_accept_dash_and_underscore() {
    let a =
        page_texts(r#"{"medu":1,"content":[{"type":"paragraph","text":"x","par-spacing":"2em"}]}"#);
    let b =
        page_texts(r#"{"medu":1,"content":[{"type":"paragraph","text":"x","par_spacing":"2em"}]}"#);
    assert_eq!(a, b);
}

#[test]
fn lengths_in_all_units() {
    for (value, ok) in [
        ("\"12pt\"", true),
        ("12", true),
        ("\"1cm\"", true),
        ("\"10mm\"", true),
        ("\"1in\"", true),
        ("\"1.5em\"", true),
        ("\"50%\"", true),
        ("\"50% - 1cm\"", true),
        ("\"1e400pt\"", false),
        ("\"NaNpt\"", false),
        ("\"12 parsecs\"", false),
    ] {
        let json =
            format!(r#"{{"medu":1,"content":[{{"type":"block","width":{value},"content":"x"}}]}}"#);
        let got = medu::parse(&json, &Limits::default()).is_ok();
        assert_eq!(got, ok, "width {value}");
    }
}

#[test]
fn named_styles_and_type_defaults() {
    let json = r##"{"medu":1,
        "styles":{
            "heading":{"color":"#ff0000"},
            "base":{"size":"20pt"},
            "big":{"extends":"base","weight":"bold"}
        },
        "content":[
            {"type":"heading","text":"Title"},
            {"type":"paragraph","style":"big","text":"Body"}
        ]}"##;
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    let mut runs = Vec::new();
    fn collect<'a>(frame: &'a Frame, out: &mut Vec<&'a medu::frame::TextRun>) {
        for (_, item) in &frame.items {
            match item {
                Item::Text(run) => out.push(run),
                Item::Group(g) => collect(&g.frame, out),
                _ => {}
            }
        }
    }
    collect(&layout.pages[0].frame, &mut runs);
    let title = runs
        .iter()
        .find(|r| r.text.contains("Title"))
        .expect("title");
    let body = runs.iter().find(|r| r.text.contains("Body")).expect("body");
    assert!(
        format!("{:?}", title.fill).contains("Rgb(1.0, 0.0, 0.0"),
        "{:?}",
        title.fill
    );
    assert_eq!(body.size, 20.0);
    assert_eq!(body.font.info().weight, 700);
}

#[test]
fn unknown_style_is_reported() {
    let p = problems(r#"{"medu":1,"content":[{"type":"paragraph","style":"nope","text":"x"}]}"#);
    assert_eq!(p[0].0, "/content/0/style");
}

#[test]
fn style_cycles_end() {
    let p = problems(
        r#"{"medu":1,"styles":{"a":{"extends":"b"},"b":{"extends":"a"}},
            "content":[{"type":"paragraph","style":"a","text":"x"}]}"#,
    );
    assert!(!p.is_empty());
}

#[test]
fn same_input_same_bytes() {
    let fonts = FontBook::new();
    for name in ["invoice", "report", "contract"] {
        let json = example(name);
        let a = medu::render_pdf(&json, &fonts, &Limits::default()).expect("render");
        let b = medu::render_pdf(&json, &FontBook::new(), &Limits::default()).expect("render");
        assert!(a.pdf == b.pdf, "{name} differs between two runs");
    }
}

#[test]
fn examples_have_their_pages_and_text() {
    let invoice = page_texts(&example("invoice"));
    assert_eq!(invoice.len(), 1);
    let report = page_texts(&example("report"));
    assert_eq!(report.len(), 3);
    let contract = page_texts(&example("contract"));
    assert_eq!(contract.len(), 2);
    for pages in [&invoice, &report, &contract] {
        assert!(pages.iter().all(|p| p.chars().count() > 200));
    }
}

// ---- limits ----

#[test]
fn limit_input_size() {
    let limits = Limits {
        max_input_bytes: 20,
        ..Limits::default()
    };
    let err =
        medu::parse(r#"{"medu":1,"content":["Hello there"]}"#, &limits).expect_err("too large");
    assert!(err.to_string().contains("20"), "{err}");
}

fn nested(depth: usize) -> String {
    let mut s = String::from(r#"{"medu":1,"content":"#);
    for _ in 0..depth {
        s.push_str(r#"{"type":"block","content":"#);
    }
    s.push_str("\"x\"");
    for _ in 0..depth {
        s.push('}');
    }
    s.push('}');
    s
}

#[test]
fn limit_depth() {
    let fonts = FontBook::new();
    assert!(medu::render_pdf(&nested(20), &fonts, &Limits::default()).is_ok());
    for depth in [60, 100, 5000, 100_000] {
        let err =
            medu::render_pdf(&nested(depth), &fonts, &Limits::default()).expect_err("too deep");
        assert!(
            matches!(
                err,
                Error::Invalid(_) | Error::Syntax { .. } | Error::Layout(_)
            ),
            "{err:?}"
        );
    }
}

#[test]
fn limit_pages() {
    let limits = Limits {
        max_pages: 3,
        ..Limits::default()
    };
    let breaks: Vec<&str> = (0..10).map(|_| r#""x",{"type":"pagebreak"}"#).collect();
    let json = format!(r#"{{"medu":1,"content":[{}]}}"#, breaks.join(","));
    let err = medu::render_pdf(&json, &FontBook::new(), &limits).expect_err("too many pages");
    assert!(matches!(err, Error::Layout(_)), "{err:?}");
    assert!(err.to_string().contains("pages"), "{err}");
}

#[test]
fn limit_paragraph() {
    let limits = Limits {
        max_paragraph_bytes: 100,
        ..Limits::default()
    };
    let json = format!(r#"{{"medu":1,"content":["{}"]}}"#, "word ".repeat(50));
    let err = medu::render_pdf(&json, &FontBook::new(), &limits).expect_err("too long");
    assert!(err.to_string().contains("paragraph"), "{err}");
}

#[test]
fn limit_time() {
    let limits = Limits {
        max_time: Some(Duration::from_millis(1)),
        ..Limits::default()
    };
    let json = format!(
        r#"{{"medu":1,"justify":true,"content":["{}"]}}"#,
        "some words to set ".repeat(8000)
    );
    let started = std::time::Instant::now();
    let err = medu::render_pdf(&json, &FontBook::new(), &limits).expect_err("too slow");
    assert!(err.to_string().contains("max_time"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn limit_rounds() {
    // A page count in the text needs a second round; more are not allowed.
    let limits = Limits {
        max_rounds: 1,
        ..Limits::default()
    };
    let json = r#"{"medu":1,"content":[[{"type":"page_count"}]]}"#;
    let out = medu::render_pdf(json, &FontBook::new(), &limits).expect("still renders");
    assert_eq!(out.pages, 1);
}

// ---- hostile input ----

fn assert_finite(frame: &Frame, case: &str) {
    for (point, item) in &frame.items {
        assert!(
            point.x.is_finite() && point.y.is_finite(),
            "{point:?} in {case}"
        );
        if let Item::Group(group) = item {
            assert_finite(&group.frame, case);
        }
    }
}

/// What must be refused when the document is read.
#[test]
fn strict_values() {
    let bad = [
        r##"{"medu":1,"fill":"#+1+2+3","content":["x"]}"##,
        r#"{"medu":1,"size":"1pt + ","content":["x"]}"#,
        r#"{"medu":1,"size":"1 - 2 - ","content":["x"]}"#,
        r#"{"medu":1,"info":{"date":"2026-+1-+1T+1:+1:+1"},"content":["x"]}"#,
        r#"{"medu":1,"info":{"date":"yesterday"},"content":["x"]}"#,
        r#"{"medu":1,"content":[{"type":"line","stroke":{"dash":[-5,10]}}]}"#,
        r#"{"medu":1,"content":[{"type":"space","amount":"-1fr"}]}"#,
        r#"{"medu":1,"styles":{"block":{"content":["x"]}},"content":["x"]}"#,
        r#"{"medu":1,"styles":{"a":{"text":"x"}},"content":["x"]}"#,
    ];
    for case in bad {
        assert!(medu::parse(case, &Limits::default()).is_err(), "{case}");
    }
    let good = [
        r#"{"medu":1,"info":{"date":"2026-01-31"},"content":["x"]}"#,
        r#"{"medu":1,"info":{"date":"2026-01-31T12:00:00Z"},"content":["x"]}"#,
        r##"{"medu":1,"content":[{"type":"block","stroke":{"thickness":"1pt","paint":"#f00"},"content":"x"}]}"##,
        r##"{"medu":1,"content":[{"type":"table","stroke":{"cap":"round","paint":"#00f"},"rows":[["a"]]}]}"##,
        r#"{"medu":1,"content":[{"type":"table","stroke":{"rows":"1pt"},"rows":[["a"]]}]}"#,
    ];
    for case in good {
        medu::parse(case, &Limits::default()).unwrap_or_else(|e| panic!("{case}: {e}"));
    }
}

#[test]
fn hostile_values_are_errors_not_crashes() {
    let fonts = FontBook::new();
    let cases = [
        r#"{"medu":1,"content":[{"type":"table","columns":1000000,"rows":[]}]}"#,
        r#"{"medu":1,"content":[{"type":"table","columns":2,"rows":[[{"type":"cell","colspan":4000000000,"content":"x"}]]}]}"#,
        r#"{"medu":1,"content":[{"type":"table","columns":2,"rows":[[{"type":"cell","rowspan":4000000000,"content":"x"}]]}]}"#,
        r#"{"medu":1,"page":{"width":0,"height":0},"content":["x"]}"#,
        r#"{"medu":1,"page":{"width":-5,"height":"1e300pt"},"content":["x"]}"#,
        r#"{"medu":1,"page":{"margin":"1000cm"},"content":["x"]}"#,
        r#"{"medu":1,"page":{"columns":100000},"content":["x"]}"#,
        r#"{"medu":1,"size":0,"content":["x y z"]}"#,
        r#"{"medu":1,"size":"1e9pt","content":["x y z"]}"#,
        r#"{"medu":1,"size":-3,"content":["x y z"]}"#,
        r#"{"medu":1,"leading":"-100em","content":["x y z","a b c"]}"#,
        r#"{"medu":1,"content":[{"type":"space","amount":"1e30pt"},"x"]}"#,
        r#"{"medu":1,"content":[{"type":"space","amount":"-1e30pt"},"x"]}"#,
        r#"{"medu":1,"content":[{"type":"block","width":"1e30pt","height":"1e30pt","content":"x"}]}"#,
        r#"{"medu":1,"content":[{"type":"block","inset":"1e30pt","content":"x"}]}"#,
        r#"{"medu":1,"content":[{"type":"block","breakable":false,"content":[{"type":"space","amount":"5000pt"},"x"]}]}"#,
        r#"{"medu":1,"content":[{"type":"link","to":"javascript:alert(1)","text":"x"}]}"#,
        r#"{"medu":1,"content":[{"type":"link","to":"file:///etc/passwd","text":"x"}]}"#,
        r#"{"medu":1,"content":["\u0000\u0001\u202e\ufffe\ud83d\ude00 \u0301\u0301\u0301"]}"#,
        r#"{"medu":1,"content":[{"type":"enum","start":18446744073709551615,"items":["a","b"]}]}"#,
        r#"{"medu":1,"content":[{"type":"list","indent":"1e20pt","items":["a",{"type":"list","items":["b"]}]}]}"#,
        r#"{"medu":1,"tracking":"1e20pt","word-spacing":"-1e20pt","content":["a b c"]}"#,
        r#"{"medu":1,"content":[{"type":"line","length":"1e30pt","stroke":"1e30pt + red"}]}"#,
        r#"{"medu":1,"content":[{"type":"rect","width":"-10pt","height":"-10pt","radius":"1e9pt"}]}"#,
        r#"{"medu":1,"content":[{"type":"table","columns":["1fr","1e300fr","0fr"],"rows":[["a","b","c"]]}]}"#,
        r#"{"medu":1,"content":[{"type":"table","columns":["-5pt","200%"],"gutter":"-1e9pt","rows":[["a","b"]]}]}"#,
        r#"{"medu":1,"page":{"header":[{"type":"space","amount":"5000pt"}],"footer":[{"type":"pagebreak"}]},"content":["x"]}"#,
        r#"{"medu":1,"content":[{"type":"pagebreak"},{"type":"colbreak"},{"type":"pagebreak"}]}"#,
        // The largest values that pass the check, so that layout sees them.
        r#"{"medu":1,"content":[{"type":"space","amount":"9e6pt"},"x"]}"#,
        r#"{"medu":1,"content":[{"type":"space","amount":"-9e6pt"},"x"]}"#,
        r#"{"medu":1,"content":[{"type":"block","width":"9e6pt","height":"9e6pt","content":"x"}]}"#,
        r#"{"medu":1,"content":[{"type":"block","inset":"9e6pt","content":"x"}]}"#,
        r#"{"medu":1,"content":[{"type":"block","inset":"-9e6pt","content":"x"},"y"]}"#,
        r#"{"medu":1,"content":[{"type":"pad","padding":"-9e6pt","content":"x"},"y"]}"#,
        r#"{"medu":1,"content":[{"type":"list","indent":"9e6pt","items":["a",{"type":"list","items":["b"]}]}]}"#,
        r#"{"medu":1,"tracking":"9e6pt","word-spacing":"-9e6pt","content":["a b c"]}"#,
        r#"{"medu":1,"content":[{"type":"line","length":"9e6pt","stroke":"9e6pt + red"}]}"#,
        r#"{"medu":1,"content":[{"type":"table","columns":2,"column-gutter":"9e6pt","rows":[["a","b"]]}]}"#,
        // What the review found.
        r#"{"medu":1,"content":[{"type":"table","rows":[[{"type":"cell","colspan":9223372036854775807},{"type":"cell","colspan":9223372036854775807},{"type":"cell","colspan":9223372036854775807}]]}]}"#,
        r#"{"medu":1,"page":{"width":5,"height":5,"margin":0},"content":["Hi"]}"#,
        r#"{"medu":1,"page":{"width":5,"margin":0},"content":["Hi"]}"#,
        r#"{"medu":1,"page":{"height":5,"margin":0},"content":["Hi"]}"#,
        r#"{"medu":1,"content":[{"type":"stack","items":["a",{"type":"space","amount":"0fr"},"b"]}]}"#,
        r#"{"medu":1,"content":[{"type":"stack","spacing":"0fr","items":["a","b"]}]}"#,
        r#"{"medu":1,"content":[["a",{"type":"space","amount":"0fr"},"b"]]}"#,
        // Transformations and columns at their limits.
        r#"{"medu":1,"content":[{"type":"rotate","angle":1000000,"reflow":true,"content":["x"]}]}"#,
        r#"{"medu":1,"content":[{"type":"skew","ax":90,"ay":90,"reflow":true,"content":["x"]}]}"#,
        r#"{"medu":1,"content":[{"type":"scale","x":"0%","reflow":true,"content":["x"]}]}"#,
        r#"{"medu":1,"content":[{"type":"scale","x":"900000%","reflow":true,"content":[{"type":"scale","x":"900000%","reflow":true,"content":[{"type":"scale","x":"900000%","reflow":true,"content":["x"]}]}]}]}"#,
        r#"{"medu":1,"content":[{"type":"scale","x":"9e6pt","content":[]}]}"#,
        r#"{"medu":1,"content":[{"type":"move","dx":"9e6pt","dy":"-9e6pt","content":["x"]}]}"#,
        r#"{"medu":1,"content":[{"type":"place","align":"bottom right","dx":"-9e6pt","content":["x"]}]}"#,
        r#"{"medu":1,"page":{"height":"auto"},"content":[{"type":"columns","count":16,"balance":true,"gutter":"9e6pt","content":["x","y"]}]}"#,
        r#"{"medu":1,"page":{"height":"2cm","margin":"9mm"},"content":["a",{"type":"columns","balance":true,"content":["x","y","z",{"type":"colbreak"},{"type":"colbreak"},{"type":"colbreak"},"w"]}]}"#,
        r#"{"medu":1,"content":[{"type":"line","stroke":{"dash":[0,0]}}]}"#,
        r#"{"medu":1,"info":{"subject":"]]>\u0000","author":["&\u0000\u0001\uffff"]},"content":["x"]}"#,
    ];
    let limits = Limits {
        max_time: Some(Duration::from_secs(10)),
        max_pages: 50,
        ..Limits::default()
    };
    for case in cases {
        // Either an error or a document; never a panic, never endless.
        let started = std::time::Instant::now();
        let result = medu::render_pdf(case, &fonts, &limits);
        assert!(started.elapsed() < Duration::from_secs(30), "slow: {case}");
        // Whatever is laid out sits at real positions.
        if let Ok(doc) = medu::parse(case, &limits)
            && let Ok(layout) = medu::layout(&doc, &fonts, &limits)
        {
            for page in &layout.pages {
                assert!(
                    page.frame.size.w.is_finite() && page.frame.size.h.is_finite(),
                    "{case}"
                );
                assert_finite(&page.frame, case);
            }
        }
        if let Ok(out) = result {
            assert!(out.pages <= 50, "{case}");
            assert!(out.pdf.starts_with(b"%PDF-"), "{case}");
        }
    }
}

fn link_targets(frame: &Frame, out: &mut Vec<medu::frame::Destination>) {
    for (_, item) in &frame.items {
        match item {
            Item::Link(dest, ..) => out.push(dest.clone()),
            Item::Group(g) => link_targets(&g.frame, out),
            _ => {}
        }
    }
}

/// Only web, mail and phone addresses leave the document. Anything else is
/// taken as a label inside it, and noted when no such label exists.
#[test]
fn only_harmless_links_leave_the_document() {
    let limits = Limits::default();
    let fonts = FontBook::new();
    for (to, outside) in [
        ("javascript:alert(1)", false),
        ("file:///etc/passwd", false),
        ("data:text/html,x", false),
        (" JavaScript:x", false),
        ("https://example.com", true),
        ("mailto:a@example.com", true),
        ("tel:+49123", true),
    ] {
        let json = format!(r#"{{"medu":1,"content":[{{"type":"link","to":"{to}","text":"x"}}]}}"#);
        let doc = medu::parse(&json, &limits).expect("valid");
        let layout = medu::layout(&doc, &fonts, &limits).expect("layout");
        let mut targets = Vec::new();
        link_targets(&layout.pages[0].frame, &mut targets);
        assert_eq!(targets.len(), 1, "{to}");
        let is_url = matches!(targets[0], medu::frame::Destination::Url(_));
        assert_eq!(is_url, outside, "{to}");
        assert_eq!(
            layout.warnings.is_empty(),
            outside,
            "{to}: {:?}",
            layout.warnings
        );
    }
}

/// A style that extends many styles that extend many styles must not take
/// long to refuse.
#[test]
fn style_fan_out_is_bounded() {
    let many = vec!["\"a\""; 200].join(",");
    let json = format!(
        r#"{{"medu":1,"styles":{{"a":{{"size":10}},"b":{{"extends":[{many}]}},"c":{{"extends":["b","b","b","b","b","b","b","b"]}},"d":{{"extends":["c","c","c","c","c","c","c","c"]}}}},
            "content":[{{"type":"paragraph","style":["d","d","d"],"text":"x"}}]}}"#
    );
    let started = std::time::Instant::now();
    assert!(medu::parse(&json, &Limits::default()).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// A small generator of repeatable noise.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn mutate(value: &mut serde_json::Value, noise: &mut Noise) {
    use serde_json::{Value, json};
    let odd = [
        json!(null),
        json!(-1),
        json!(0),
        json!(1e308),
        json!(4294967296u64),
        json!("1e30pt"),
        json!("-1e30pt"),
        json!("100%"),
        json!("0fr"),
        json!(""),
        json!("auto"),
        json!([]),
        json!({}),
        json!(true),
        json!([[[["x"]]]]),
        json!({"type":"table","columns":3,"rows":[["a",{"type":"cell","colspan":3,"rowspan":2,"content":"b"}]]}),
        json!({"type":"block","breakable":false,"height":"3000pt","content":"x"}),
        json!("\u{202e}\u{5d0}\u{5d1} abc \u{301}\u{200d}"),
    ];
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            if keys.is_empty() {
                return;
            }
            let key = &keys[noise.below(keys.len())];
            match noise.below(4) {
                0 => {
                    map.insert(key.clone(), odd[noise.below(odd.len())].clone());
                }
                1 => {
                    map.remove(key);
                }
                _ => {
                    if let Some(v) = map.get_mut(key) {
                        mutate(v, noise);
                    }
                }
            }
        }
        Value::Array(list) => {
            if list.is_empty() {
                return;
            }
            let i = noise.below(list.len());
            match noise.below(5) {
                0 => list[i] = odd[noise.below(odd.len())].clone(),
                1 => {
                    let copy = list[i].clone();
                    for _ in 0..noise.below(40) {
                        list.push(copy.clone());
                    }
                }
                _ => mutate(&mut list[i], noise),
            }
        }
        other => *other = odd[noise.below(odd.len())].clone(),
    }
}

/// Changes the examples in thousands of small ways. Whatever comes out is
/// either refused or set; nothing panics and nothing runs away.
#[test]
fn changed_examples_never_crash() {
    let fonts = FontBook::new();
    let limits = Limits {
        max_time: Some(Duration::from_secs(5)),
        max_pages: 40,
        ..Limits::default()
    };
    let rounds: usize = std::env::var("MEDU_MUTATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
    for name in ["invoice", "report", "contract"] {
        let base: serde_json::Value = serde_json::from_str(&example(name)).expect("json");
        for _ in 0..rounds {
            let mut doc = base.clone();
            for _ in 0..=noise.below(4) {
                mutate(&mut doc, &mut noise);
            }
            let text = doc.to_string();
            let started = std::time::Instant::now();
            let result = medu::render_pdf(&text, &fonts, &limits);
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "slow input: {text}"
            );
            if let Ok(out) = result {
                assert!(out.pages <= 40);
            }
        }
    }
}

/// Cuts and garbles the bytes of an example; the reader must refuse them
/// politely.
#[test]
fn broken_bytes_never_crash() {
    let limits = Limits::default();
    let base = example("invoice").into_bytes();
    let mut noise = Noise(42);
    for _ in 0..300 {
        let mut bytes = base.clone();
        match noise.below(3) {
            0 => bytes.truncate(noise.below(bytes.len())),
            1 => {
                for _ in 0..8 {
                    let i = noise.below(bytes.len());
                    bytes[i] = (noise.next() & 0x7f) as u8;
                }
            }
            _ => {
                let i = noise.below(bytes.len());
                let j = noise.below(bytes.len());
                bytes.swap(i, j);
            }
        }
        if let Ok(text) = String::from_utf8(bytes) {
            let _ = medu::parse(&text, &limits);
        }
    }
}

/// Every JSON example in the format guide is valid and renders.
#[test]
fn docs_examples_render() {
    let read = |name: &str| {
        let path = format!("{}/../../docs/{name}.md", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(path).expect("format guide")
    };
    let text = read("FORMAT") + &read("CORE") + &read("TEMPLATES");
    let fonts = FontBook::new();
    let mut count = 0;
    for block in text.split("```json\n").skip(1) {
        let json = block.split("```").next().expect("end of block");
        let out = medu::render_pdf(json, &fonts, &Limits::default())
            .unwrap_or_else(|e| panic!("{e}\nin:\n{json}"));
        assert!(out.warnings.is_empty(), "{:?}\nin:\n{json}", out.warnings);
        count += 1;
    }
    assert!(count >= 8, "found only {count} examples");
}

/// Other programs rely on the names in docs/CORE.md. If this test fails, the
/// change has to go, not the test.
#[test]
fn core_is_stable() {
    let schema = medu::schema();
    let defs = &schema["$defs"];
    let has = |def: &str, names: &str| {
        for name in names.split_whitespace() {
            let found = &defs[def]["properties"][name];
            assert!(found.is_object(), "{def} has lost {name}");
        }
    };
    let text = "font size weight italic color lang align justify underline strike highlight";
    let elements = [
        ("paragraph", "Par", "text"),
        ("heading", "Heading", "text level numbering label outlined"),
        ("list", "List", "items marker tight"),
        ("enum", "Enum", "items numbering start tight"),
        (
            "table",
            "Table",
            "columns column_align header rows footer fill stroke inset width label",
        ),
        ("image", "Image", "src alt width height fit"),
        ("figure", "Figure", "content caption label kind"),
        ("footnote", "Footnote", "content"),
        ("link", "Link", "to text"),
        ("ref", "Ref", "to"),
        ("pagebreak", "Pagebreak", ""),
        ("linebreak", "Linebreak", ""),
        ("span", "Span", "text"),
        ("strong", "Span", "text"),
        ("emph", "Span", "text"),
        ("underline", "Span", "text"),
        ("strike", "Span", "text"),
        ("sub", "Span", "text"),
        ("super", "Span", "text"),
        ("code", "Code", "text"),
    ];
    let known = defs["Element"]["oneOf"].as_array().expect("elements");
    for (kind, def, names) in elements {
        let reference = format!("#/$defs/{def}");
        let found = known.iter().any(|e| {
            e["allOf"][0]["properties"]["type"]["const"] == kind
                && e["allOf"][1]["$ref"] == reference.as_str()
        });
        assert!(found, "the element {kind} is gone");
        has(def, names);
        if !matches!(kind, "image" | "pagebreak" | "linebreak") {
            has(def, text);
        }
    }
    has("Cell", "content colspan rowspan align fill stroke inset");
    has("Cell", text);
    has("Document", "medu content styles info page data components");
    has("Document", text);
    has("Info", "title author subject keywords date");
    has(
        "PageSetup",
        "paper width height landscape margin header footer",
    );
}

// ---- templates ----

/// The invoice built from a template and a data file says the same as the
/// invoice that was written out by hand.
#[test]
fn template_invoice_equals_the_written_one() {
    let limits = Limits::default();
    let fonts = FontBook::new();
    let data: serde_json::Value = serde_json::from_str(&example("invoice-data")).expect("data");
    let doc = medu::parse_with_data(&example("invoice-template"), Some(&data), &limits)
        .expect("template");
    let filled = medu::layout(&doc, &fonts, &limits).expect("layout");
    let written = page_texts(&example("invoice"));
    assert_eq!(filled.pages.len(), 1);
    let mut text = String::new();
    text_of(&filled.pages[0].frame, &mut text);
    // Money and percentages are set with a no-break space.
    assert_eq!(
        text.replace('\u{a0}', " "),
        written[0].replace('\u{a0}', " ")
    );
}

#[test]
fn template_problems_have_paths() {
    let json = r#"{"medu":1,"data":{"total":5},"content":["ok","{{totl | currency:EUR}}"]}"#;
    match medu::parse(json, &Limits::default()) {
        Err(Error::Invalid(p)) => {
            assert_eq!(p[0].path, "/content/1");
            assert!(p[0].hint.as_deref().is_some_and(|h| h.contains("total")));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn plain_documents_keep_their_braces() {
    let pages = page_texts(r#"{"medu":1,"content":["Write {{name}} here."]}"#);
    assert!(pages[0].contains("{{name}}"));
}

#[test]
fn template_limits_apply() {
    let mut limits = Limits::default();
    limits.template.max_nodes = 1000;
    let json = r#"{"medu":1,"data":{"l":[1,2,3,4,5,6,7,8,9,10]},"content":[
        {"type":"each","in":"l","content":[{"type":"each","in":"l","content":[
        {"type":"each","in":"l","content":[{"type":"each","in":"l","content":["x"]}]}]}]}]}"#;
    let err = medu::parse(json, &limits).expect_err("too large");
    assert!(err.to_string().contains("more than 1000 values"), "{err}");
}

// ---- pictures ----

const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn logo() -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/data/logo.png",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("logo")
}

fn render_with(json: &str, files: &medu::Files, limits: &Limits) -> Result<medu::Rendered, Error> {
    medu::render(&medu::Input {
        json,
        data: None,
        fonts: &FontBook::new(),
        files,
        limits,
    })
}

fn images_of(frame: &Frame, out: &mut Vec<medu::frame::ImageItem>) {
    for (_, item) in &frame.items {
        match item {
            Item::Image(image) => out.push(image.clone()),
            Item::Group(g) => images_of(&g.frame, out),
            _ => {}
        }
    }
}

#[test]
fn pictures_from_files_and_data_addresses() {
    let mut files = medu::Files::new();
    assert!(files.insert("logo.png", logo()));
    let json = format!(
        r#"{{"medu":1,"content":[
            {{"type":"image","src":"logo.png"}},
            {{"type":"image","src":"logo.png","width":"3cm"}},
            {{"type":"image","src":"{PIXEL}","width":"1cm","height":"2cm","fit":"stretch"}}
        ]}}"#
    );
    let limits = Limits::default();
    let out = render_with(&json, &files, &limits).expect("render");
    assert_eq!(out.pages, 1);
    assert!(out.warnings.is_empty());

    let doc = medu::parse(&json, &limits).expect("valid");
    let layout = medu::layout_with_files(&doc, &FontBook::new(), &files, &limits).expect("layout");
    let mut images = Vec::new();
    images_of(&layout.pages[0].frame, &mut images);
    assert_eq!(images.len(), 3);
    // 120 pixels at 144 dpi are 60pt.
    assert!(
        (images[0].size.w - 60.0).abs() < 0.01,
        "{:?}",
        images[0].size
    );
    assert!((images[0].size.h - 60.0).abs() < 0.01);
    assert!((images[1].size.w - 85.04).abs() < 0.01);
    assert!((images[1].size.h - 85.04).abs() < 0.01);
    assert!((images[2].size.w - 28.35).abs() < 0.01);
    assert!((images[2].size.h - 56.69).abs() < 0.01);
}

#[test]
fn a_picture_that_was_not_handed_over_is_an_error() {
    let mut files = medu::Files::new();
    files.insert("logo.png", logo());
    for src in [
        "logo.pgn",
        "/etc/passwd",
        "../logo.png",
        "https://example.com/x.png",
        "file:///etc/hosts",
    ] {
        let json = format!(r#"{{"medu":1,"content":[{{"type":"image","src":"{src}"}}]}}"#);
        let err = render_with(&json, &files, &Limits::default()).expect_err("no such file");
        let Error::Invalid(problems) = err else {
            panic!("{err:?}");
        };
        assert_eq!(problems[0].path, "/content/0/src");
        assert!(problems[0].message.starts_with("there is no file named"));
    }
    let json = r#"{"medu":1,"content":[{"type":"image","src":"logo.pgn"}]}"#;
    let err = render_with(json, &files, &Limits::default()).expect_err("no such file");
    assert!(err.to_string().contains("logo.png"), "{err}");
}

#[test]
fn limit_picture_pixels() {
    let mut files = medu::Files::new();
    files.insert("logo.png", logo());
    let json = r#"{"medu":1,"content":[{"type":"image","src":"logo.png"}]}"#;
    let limits = Limits {
        max_image_pixels: 1000,
        ..Limits::default()
    };
    let err = render_with(json, &files, &limits).expect_err("too many pixels");
    assert!(err.to_string().contains("120 x 120"), "{err}");
    let limits = Limits {
        max_total_image_pixels: 14_400 + 10,
        ..Limits::default()
    };
    assert!(render_with(json, &files, &limits).is_ok());
    let two = format!(
        r#"{{"medu":1,"content":[{{"type":"image","src":"logo.png"}},{{"type":"image","src":"logo.png"}},{{"type":"image","src":"{PIXEL}"}},{{"type":"image","src":"{}"}}]}}"#,
        PIXEL.replace("data:image/png", "data:image/x-png")
    );
    // The same file twice counts once; two different ones add up.
    let limits = Limits {
        max_total_image_pixels: 14_400 + 1,
        ..Limits::default()
    };
    assert!(render_with(&two, &files, &limits).is_err());
}

/// Damaged pictures are refused; nothing crashes and nothing hangs.
#[test]
fn damaged_pictures_never_crash() {
    let good = logo();
    let mut noise = Noise(7);
    for round in 0..120 {
        let mut bytes = good.clone();
        match round % 3 {
            0 => bytes.truncate(noise.below(bytes.len())),
            1 => {
                for _ in 0..4 {
                    let i = 8 + noise.below(bytes.len() - 8);
                    bytes[i] = (noise.next() & 0xff) as u8;
                }
            }
            _ => {
                // A header that promises a huge picture.
                bytes[16..24].copy_from_slice(&[0x7f, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff]);
            }
        }
        let mut files = medu::Files::new();
        files.insert("p", bytes);
        let json = r#"{"medu":1,"content":[{"type":"image","src":"p","width":"2cm"}]}"#;
        let started = std::time::Instant::now();
        let _ = render_with(json, &files, &Limits::default());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
    for src in [
        "data:",
        "data:image/png;base64,",
        "data:image/png;base64,AAAA",
        "data:image/png;base64,%%%",
        "data:image/png,plain",
    ] {
        let json = format!(r#"{{"medu":1,"content":[{{"type":"image","src":"{src}"}}]}}"#);
        assert!(
            render_with(&json, &medu::Files::new(), &Limits::default()).is_err(),
            "{src}"
        );
    }
}

#[test]
fn odd_picture_sizes_are_harmless() {
    let mut files = medu::Files::new();
    files.insert("logo.png", logo());
    for (w, h) in [
        ("0", "0"),
        ("-5cm", "3cm"),
        ("1e30pt", "1e30pt"),
        ("100%", "100%"),
        ("1fr", "auto"),
        ("1e-30pt", "5cm"),
    ] {
        for fit in ["cover", "contain", "stretch"] {
            let json = format!(
                r#"{{"medu":1,"content":[{{"type":"image","src":"logo.png","width":"{w}","height":"{h}","fit":"{fit}"}},
                    ["text ", {{"type":"image","src":"logo.png","width":"{w}","height":"{h}","fit":"{fit}"}}]]}}"#
            );
            let limits = Limits {
                max_pages: 20,
                ..Limits::default()
            };
            if let Ok(out) = render_with(&json, &files, &limits) {
                assert!(out.pages <= 20);
            }
        }
    }
}

// ---- figures, references, contents ----

const LONG_DOC: &str = r#"{"medu":1,"lang":"de","page":{"paper":"a6","numbering":"1",
  "header":[[{"type":"running-heading"}]]},"content":[
  {"type":"outline"},
  {"type":"outline","target":"figure","title":"Abbildungen"},
  {"type":"pagebreak"},
  {"type":"heading","text":"Einleitung","numbering":"1.1","label":"a"},
  ["Siehe ",{"type":"ref","to":"f"}," auf ",{"type":"ref","to":"f","form":"page"},
   " und ",{"type":"ref","to":"a"},"."],
  {"type":"pagebreak"},
  "Noch Einleitung.",
  {"type":"heading","text":"Zahlen","numbering":"1.1"},
  {"type":"pagebreak"},
  {"type":"figure","label":"f","caption":"Ein Feld","content":[
    {"type":"rect","width":"3cm","height":"1cm"}]},
  {"type":"figure","caption":"Werte","content":[{"type":"table","rows":[["a"]]}]}
]}"#;

#[test]
fn contents_references_and_running_headings() {
    let pages = page_texts(LONG_DOC);
    assert_eq!(pages.len(), 4);
    let squeezed: Vec<String> = pages
        .iter()
        .map(|p| p.replace(['.', ' ', '\u{2060}'], ""))
        .collect();
    // The table of contents knows the pages; the list of figures leaves
    // the table out.
    assert!(squeezed[0].contains("1Einleitung2"), "{}", pages[0]);
    assert!(squeezed[0].contains("2Zahlen3"), "{}", pages[0]);
    assert!(
        squeezed[0].contains("Abbildung\u{a0}1EinFeld4"),
        "{}",
        pages[0]
    );
    assert!(!squeezed[0].contains("Werte"), "{}", pages[0]);
    // References name the kind, the number and the page.
    assert!(
        pages[1].contains("Siehe Abbildung\u{a0}1 auf Seite\u{a0}4 und Abschnitt\u{a0}1."),
        "{}",
        pages[1]
    );
    // The header: the heading that starts on the page, else the last one.
    assert!(pages[1].contains("1 Einleitung"), "{}", pages[1]);
    assert!(pages[2].contains("2 Zahlen"), "{}", pages[2]);
    assert!(!pages[2].contains("1 Einleitung"), "{}", pages[2]);
    assert!(pages[3].contains("2 Zahlen"), "{}", pages[3]);
    // Captions count figures and tables apart.
    assert!(
        pages[3].contains("Abbildung\u{a0}1: Ein Feld"),
        "{}",
        pages[3]
    );
    assert!(pages[3].contains("Tabelle\u{a0}1: Werte"), "{}", pages[3]);
}

#[test]
fn unknown_reference_warns() {
    let json = r#"{"medu":1,"content":[
        {"type":"heading","text":"A","label":"intro"},
        [{"type":"ref","to":"intra"}]]}"#;
    let out = medu::render_pdf(json, &FontBook::new(), &Limits::default()).expect("render");
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("intra") && w.contains("intro")),
        "{:?}",
        out.warnings
    );
    assert!(page_texts(json)[0].contains("??"));
}

#[test]
fn quotes_in_the_line_and_as_blocks() {
    let json = r#"{"medu":1,"lang":"de","content":[
        ["Er sagte ",{"type":"quote","content":"nein"},"."],
        {"type":"quote","block":true,"attribution":"Sokrates","content":"Ich weiß."}]}"#;
    let text = &page_texts(json)[0];
    assert!(text.contains("Er sagte „nein“."), "{text}");
    assert!(text.contains("Ich weiß."), "{text}");
    assert!(text.contains("\u{2014} Sokrates"), "{text}");
}

// ---- findings of the review ----

fn wrapped(depth: usize, open: &str, close: &str) -> String {
    let mut s = String::from(r#"{"medu":1,"content":["#);
    for _ in 0..depth {
        s.push_str(open);
    }
    s.push_str("\"x\"");
    for _ in 0..depth {
        s.push_str(close);
    }
    s.push_str("]}");
    s
}

/// The nesting limit means elements, whatever their kind, and checking and
/// rendering agree on it.
#[test]
fn nesting_counts_elements_once() {
    let fonts = FontBook::new();
    let limits = Limits::default();
    let kinds = [
        (r#"{"type":"block","content":["#, "]}"),
        (r#"{"type":"list","items":[["#, "]]}"),
        (r#"{"type":"enum","items":[["#, "]]}"),
        (r#"{"type":"table","rows":[[["#, "]]]}"),
        (r#"{"type":"emph","text":["#, "]}"),
        (r#"{"type":"box","content":["#, "]}"),
        (r#"{"type":"quote","block":true,"content":["#, "]}"),
        (r#"{"type":"figure","content":["#, "]}"),
        (r#"{"type":"columns","balance":true,"content":["#, "]}"),
        (r#"{"type":"place","content":["#, "]}"),
        (
            r#"{"type":"rotate","angle":5,"reflow":true,"content":["#,
            "]}",
        ),
        (
            r#"{"type":"terms","items":[{"term":"t","description":["#,
            "]}]}",
        ),
    ];
    for (open, close) in kinds {
        // JSON itself may end some kinds before the limit does.
        let deepest = (1..=limits.max_depth)
            .rev()
            .find(|d| medu::parse(&wrapped(*d, open, close), &limits).is_ok())
            .expect("some depth");
        assert!(deepest >= 24, "{open}: {deepest}");
        for depth in [deepest / 2, deepest] {
            medu::render_pdf(&wrapped(depth, open, close), &fonts, &limits)
                .unwrap_or_else(|e| panic!("{open} at {depth}: {e}"));
        }
        let json = wrapped(limits.max_depth + 1, open, close);
        assert!(medu::parse(&json, &limits).is_err(), "{open}");
    }
}

/// A property on the element wins over a style however either is spelled.
#[test]
fn element_beats_style_in_any_spelling() {
    for (in_style, on_element) in [
        ("par_spacing", "par-spacing"),
        ("par-spacing", "par_spacing"),
    ] {
        let mut items = String::new();
        for _ in 0..10 {
            items.push_str(&format!(
                r#"{{"type":"p","style":"big","{on_element}":"0pt","text":"a"}},"#
            ));
        }
        let json = format!(
            r#"{{"medu":1,"styles":{{"big":{{"{in_style}":"300pt"}}}},"content":[{}"z"]}}"#,
            items
        );
        assert_eq!(
            page_texts(&json).len(),
            1,
            "{in_style} against {on_element}"
        );
    }
}

/// Styles cannot multiply a document.
#[test]
fn styles_are_paid_for() {
    let font = "x".repeat(100_000);
    let mut items = String::new();
    for _ in 0..3000 {
        items.push_str(r#"{"type":"p","text":"a"},"#);
    }
    let json = format!(
        r#"{{"medu":1,"styles":{{"paragraph":{{"font":["{font}"]}}}},"content":[{items}"z"]}}"#
    );
    let err = medu::parse(&json, &Limits::default()).expect_err("too much");
    assert!(err.to_string().contains("styles add too much"), "{err}");
}

/// Labels are places that others can lead to.
#[test]
fn labels_are_named_destinations() {
    let json = r#"{"medu":1,"content":[{"type":"heading","text":"A","label":"intro"},
        {"type":"heading","text":"B"},{"type":"table","label":"tab","rows":[["a"]]}]}"#;
    let pdf = medu::render_pdf(json, &FontBook::new(), &Limits::default())
        .expect("a PDF")
        .pdf;
    let text = String::from_utf8_lossy(&pdf);
    let from = text.find("/Dests<</Names[").expect("the names");
    let names = text[from..].split(']').next().expect("an end");
    assert_eq!(names.matches('(').count(), 2, "{names}");
    assert!(
        names.contains("(intro)") && names.contains("(tab)"),
        "{names}"
    );
}

/// Headings keep their number, bookmark and link target wherever they are,
/// and tables can be linked to.
#[test]
fn headings_and_tables_inside_other_elements_are_found() {
    let json = r#"{"medu":1,"content":[
        {"type":"terms","items":[{"term":"T","description":["x",
            {"type":"heading","text":"InTerms","numbering":"1.","label":"L"}]}]},
        {"type":"quote","block":true,"content":[
            {"type":"heading","text":"InQuote","numbering":"1."}]},
        {"type":"figure","content":[{"type":"heading","text":"InFigure","numbering":"1."}]},
        ["go ",{"type":"link","to":"L","text":"there"},
         " and ",{"type":"link","to":"tab","text":"table"}],
        {"type":"table","label":"tab","rows":[["a"]]},
        {"type":"heading","text":"Top","numbering":"1."}]}"#;
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
    let titles: Vec<&str> = layout
        .outline
        .iter()
        .filter(|e| e.bookmarked)
        .map(|e| e.title.as_str())
        .collect();
    assert_eq!(
        titles,
        ["1. InTerms", "2. InQuote", "3. InFigure", "4. Top"]
    );
    let mut anchors = Vec::new();
    anchors_of(&layout.pages[0].frame, &mut anchors);
    for wanted in ["L", "tab"] {
        assert!(
            anchors.iter().any(|a| a == wanted),
            "{wanted} in {anchors:?}"
        );
    }
    let text = &page_texts(json)[0];
    for number in ["1.", "2.", "3.", "4."] {
        assert!(text.contains(number), "{number} in {text}");
    }
}

fn anchors_of(frame: &Frame, out: &mut Vec<String>) {
    for (_, item) in &frame.items {
        match item {
            Item::Anchor(name) => out.push(name.to_string()),
            Item::Group(group) => anchors_of(&group.frame, out),
            _ => {}
        }
    }
}

#[test]
fn labels_used_twice_are_reported() {
    let json = r#"{"medu":1,"content":[
        {"type":"heading","text":"A","label":"x"},
        {"type":"heading","text":"B","label":"x"}]}"#;
    let out = medu::render_pdf(json, &FontBook::new(), &Limits::default()).expect("render");
    assert!(
        out.warnings.iter().any(|w| w.contains("more than once")),
        "{:?}",
        out.warnings
    );
}

/// Inputs that once took minutes.
#[test]
fn slow_inputs_stay_fast() {
    let fonts = FontBook::new();
    let limits = Limits::default();
    let marks = format!(
        r#"{{"medu":1,"content":["a{}"]}}"#,
        "\u{0301}".repeat(60_000)
    );
    let missing = format!(
        r#"{{"medu":1,"content":["{}"]}}"#,
        "\u{4e2d}".repeat(60_000)
    );
    let mut nested = String::from("\"leaf\"");
    for _ in 0..30 {
        nested = format!(r#"{{"type":"table","rows":[[{nested},"b"]]}}"#);
    }
    let nested = format!(r#"{{"medu":1,"content":[{nested}]}}"#);
    let mut keys = String::new();
    for i in 0..60_000 {
        keys.push_str(&format!(r#""{}{i:07}":1,"#, "k".repeat(50)));
    }
    let keys = format!(r#"{{{keys}"medu":1,"content":[]}}"#);
    let text = |t: &str| format!(r#"{{"medu":1,"content":["{t}"]}}"#);
    for (name, json) in [
        ("links", text(&"[](#".repeat(1_000_000))),
        (
            "links without an end",
            text(&format!("# {}", "](".repeat(1_000_000))),
        ),
        ("asterisks", text(&"**a ".repeat(1_000_000))),
        ("mixed letters", text(&"\u{4e2d}\u{2603}".repeat(20_000))),
        (
            "mixed letters from the right",
            text(&"\u{4e2d}\u{2603}\u{5d0}".repeat(20_000)),
        ),
        ("marks", marks),
        ("missing", missing),
        ("nested", nested),
        ("keys", keys),
    ] {
        let started = std::time::Instant::now();
        let _ = medu::render_pdf(&json, &fonts, &limits);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{name} took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn full_enum_numbers_show_their_parents() {
    let json = r#"{"medu":1,"content":[{"type":"enum","numbering":"1.1","full":true,"items":[
        ["First",{"type":"enum","numbering":"1.1","full":true,"items":["a","b"]}],
        ["Second",{"type":"enum","numbering":"1.1","full":true,"items":["c"]}]]}]}"#;
    let text = &page_texts(json)[0];
    for number in ["1.1", "1.2", "2.1"] {
        assert!(text.contains(number), "{number} in {text}");
    }
}

// ---- footnotes ----

fn notes_of(frame: &Frame, out: &mut Vec<u32>) {
    for (_, item) in &frame.items {
        match item {
            Item::Note(id) => out.push(*id),
            Item::Group(group) => notes_of(&group.frame, out),
            _ => {}
        }
    }
}

/// Every footnote stands on the page that calls it, once, in order.
#[test]
fn footnotes_stay_with_their_text() {
    let lorem = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor.";
    let mut items = String::new();
    for i in 1..=30 {
        items.push_str(&format!(
            r#"["Paragraph {i}",{{"type":"footnote","content":"Note text {i}."}}," says: {lorem}"],"#
        ));
    }
    let json = format!(
        r#"{{"medu":1,"page":{{"paper":"a6"}},"content":[
            {{"type":"outline"}},
            {{"type":"heading","text":["Title",{{"type":"footnote","content":"Note text 0."}}]}},
            {items}"end"]}}"#
    );
    let limits = Limits::default();
    let doc = medu::parse(&json, &limits).expect("valid");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    assert!(layout.pages.len() > 3);
    let mut seen = 0;
    for page in &layout.pages {
        let mut text = String::new();
        text_of(&page.frame, &mut text);
        let mut called = Vec::new();
        notes_of(&page.frame, &mut called);
        for id in &called {
            // The heading comes first, so note 0 is its note.
            assert!(
                text.contains(&format!("Note text {id}.")),
                "note {id} is not on its page"
            );
            seen += 1;
        }
        assert_eq!(
            text.matches("Note text").count(),
            called.len(),
            "a page holds notes that it does not call"
        );
        // The foot of the page is never overrun, and the notes are in order.
        let mut at = Vec::new();
        text_places(&page.frame, medu::geom::Transform::IDENTITY, &mut at);
        let mut last = 0.0;
        for (text, _, y) in &at {
            assert!(*y < page.frame.size.h, "\"{text}\" at {y}");
            if text.contains("Note text") {
                assert!(*y > last, "\"{text}\" is out of order");
                last = *y;
            }
        }
    }
    assert_eq!(seen, 31);
}

#[test]
fn footnotes_are_numbered_by_pattern() {
    let json = r#"{"medu":1,"content":[[
        "a",{"type":"footnote","numbering":"a","content":"first"},
        " b",{"type":"footnote","numbering":"a","content":"second"}]]}"#;
    let text = &page_texts(json)[0];
    assert!(text.contains("afirst"), "{text}");
    assert!(text.contains("bsecond"), "{text}");
}

// ---- the PDF file ----

fn with_pdf(name: &str, pdf: &str) -> String {
    let mut doc: serde_json::Value = serde_json::from_str(&example(name)).expect("example");
    doc["pdf"] = serde_json::from_str(pdf).expect("pdf settings");
    doc["info"]["date"] = "2026-12-18".into();
    doc.to_string()
}

fn has(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// The examples can be written to every archive standard on offer, and the
/// file says which one it follows.
#[test]
fn examples_as_pdf_a() {
    let fonts = FontBook::new();
    let limits = Limits::default();
    for (standard, part, level) in [
        ("a-1b", "1", Some("B")),
        ("a-2b", "2", Some("B")),
        ("a-2u", "2", Some("U")),
        ("a-3b", "3", Some("B")),
        ("a-3u", "3", Some("U")),
        ("a-4", "4", None),
        ("a-4e", "4", Some("E")),
    ] {
        for name in ["invoice", "report", "contract"] {
            let json = with_pdf(name, &format!(r#"{{"standard":"{standard}"}}"#));
            let out = medu::render_pdf(&json, &fonts, &limits)
                .unwrap_or_else(|e| panic!("{name} as {standard}: {e}"));
            assert!(
                has(&out.pdf, &format!("<pdfaid:part>{part}</pdfaid:part>")),
                "{name} as {standard}"
            );
            if let Some(level) = level {
                assert!(
                    has(
                        &out.pdf,
                        &format!("<pdfaid:conformance>{level}</pdfaid:conformance>")
                    ),
                    "{name} as {standard}"
                );
            }
        }
    }
}

#[test]
fn pdf_standards_refuse_what_they_cannot_hold() {
    let fonts = FontBook::new();
    let limits = Limits::default();
    // No date.
    let err = medu::render_pdf(
        r#"{"medu":1,"pdf":{"standard":"a-2b"},"content":["x"]}"#,
        &fonts,
        &limits,
    )
    .expect_err("no date");
    assert!(err.to_string().contains("info.date"), "{err}");
    // Transparency in PDF/A-1.
    let err = medu::render_pdf(
        r##"{"medu":1,"info":{"date":"2026-01-31"},"pdf":{"standard":"a-1b"},
            "content":[{"type":"rect","width":"1cm","height":"1cm","fill":"#ff000080"}]}"##,
        &fonts,
        &limits,
    )
    .expect_err("transparency");
    assert!(err.to_string().contains("transparency"), "{err}");
    // A version the standard does not allow.
    let err = medu::render_pdf(
        r#"{"medu":1,"info":{"date":"2026-01-31"},"pdf":{"standard":"a-1b","version":"2.0"},"content":["x"]}"#,
        &fonts,
        &limits,
    )
    .expect_err("version");
    assert!(err.to_string().contains("do not go together"), "{err}");
    // The version alone is honoured.
    for version in ["1.4", "1.5", "1.6", "1.7", "2.0"] {
        let json = format!(r#"{{"medu":1,"pdf":{{"version":"{version}"}},"content":["x"]}}"#);
        let out = medu::render_pdf(&json, &fonts, &limits).expect("render");
        assert!(
            out.pdf.starts_with(format!("%PDF-{version}").as_bytes()),
            "{version}"
        );
    }
}

// ---- columns and transformations ----

fn layout_of(json: &str) -> medu::layout::pages::Layout {
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid document");
    medu::layout(&doc, &FontBook::new(), &limits).expect("layout")
}

/// Where each run of text starts, through all groups.
fn text_places(frame: &Frame, ts: medu::geom::Transform, out: &mut Vec<(String, f64, f64)>) {
    use medu::geom::Transform;
    for (pos, item) in &frame.items {
        match item {
            Item::Text(run) => {
                let p = ts.apply(*pos);
                out.push((run.text.clone(), p.x, p.y));
            }
            Item::Group(g) => {
                let local = Transform::translate(pos.x, pos.y).pre_concat(g.transform);
                text_places(&g.frame, ts.pre_concat(local), out);
            }
            _ => {}
        }
    }
}

fn places(json: &str, page: usize) -> Vec<(String, f64, f64)> {
    let layout = layout_of(json);
    let mut out = Vec::new();
    text_places(
        &layout.pages[page].frame,
        medu::geom::Transform::IDENTITY,
        &mut out,
    );
    out
}

fn place_of(places: &[(String, f64, f64)], text: &str) -> (f64, f64) {
    let (_, x, y) = places
        .iter()
        .find(|(t, _, _)| t.contains(text))
        .unwrap_or_else(|| panic!("{text} in {places:?}"));
    (*x, *y)
}

fn items(n: usize) -> String {
    (0..n)
        .map(|i| format!(r#""item {i:03}""#))
        .collect::<Vec<_>>()
        .join(",")
}

/// Columns begin under what came before, fill one after the other, and go
/// on with the full height of the next page. Nothing is lost.
#[test]
fn columns_fill_in_order_over_pages() {
    let json = format!(
        r#"{{"medu":1,"page":{{"paper":"a6"}},"content":["Intro",
            {{"type":"columns","count":2,"content":[{}]}},"After"]}}"#,
        items(60)
    );
    let layout = layout_of(&json);
    // The first column of the second page is full, so what follows the
    // columns starts a third.
    assert_eq!(layout.pages.len(), 3);
    assert!(page_texts(&json)[2].contains("After"));
    let all = page_texts(&json).concat();
    let mut from = 0;
    for i in 0..60 {
        let at = all[from..].find(&format!("item {i:03}")).expect("in order");
        from += at;
    }
    let first = places(&json, 0);
    let intro = place_of(&first, "Intro");
    let left = place_of(&first, "item 000");
    let right = first
        .iter()
        .filter(|(t, x, _)| t.starts_with("item") && *x > left.0 + 50.0)
        .map(|(_, _, y)| *y)
        .fold(f64::INFINITY, f64::min);
    assert!(left.1 > intro.1);
    assert!((right - left.1).abs() < 0.01, "{right} and {}", left.1);
    // On the next page the columns start at the top.
    let second = places(&json, 1);
    let top = second.iter().map(|p| p.2).fold(f64::INFINITY, f64::min);
    assert!(top < left.1);
}

#[test]
fn balanced_columns_end_together() {
    for (n, page) in [(12, 0), (60, 1)] {
        let json = format!(
            r#"{{"medu":1,"page":{{"paper":"a6"}},"content":["Intro",
                {{"type":"columns","count":2,"balance":true,"content":[{}]}}]}}"#,
            items(n)
        );
        let layout = layout_of(&json);
        assert_eq!(layout.pages.len(), page + 1);
        let here = places(&json, page);
        let here: Vec<_> = here.iter().filter(|p| p.0.starts_with("item")).collect();
        let split = here.iter().map(|p| p.1).fold(0.0, f64::max) - 1.0;
        let count = |right: bool| here.iter().filter(|p| (p.1 > split) == right).count();
        assert!(count(false).abs_diff(count(true)) <= 1, "{here:?}");
        let last = page_texts(&json).concat();
        assert!(last.contains(&format!("item {:03}", n - 1)));
    }
}

#[test]
fn tables_break_over_columns() {
    let rows: Vec<String> = (0..70).map(|i| format!(r#"["r{i:03}","x"]"#)).collect();
    let json = format!(
        r#"{{"medu":1,"page":{{"paper":"a6"}},"content":["Intro",
            {{"type":"columns","content":[{{"type":"table","columns":2,
              "header":[["H","X"]],"rows":[{}]}}]}}]}}"#,
        rows.join(",")
    );
    let text = page_texts(&json).concat();
    for i in 0..70 {
        assert_eq!(text.matches(&format!("r{i:03}")).count(), 1, "row {i}");
    }
    for (_, _, y) in places(&json, 0) {
        assert!(
            y < 420.0 - 35.0 + 1.0,
            "a row stands below the page body: {y}"
        );
    }
}

#[test]
fn placed_content_takes_no_room() {
    let plain = places(r#"{"medu":1,"content":["One","Two"]}"#, 0);
    let json = r#"{"medu":1,"content":["One",
        {"type":"place","align":"bottom right","content":["Corner"]},
        {"type":"place","align":"right","content":["Beside"]},"Two"]}"#;
    let with = places(json, 0);
    assert_eq!(place_of(&plain, "Two"), place_of(&with, "Two"));
    assert_eq!(place_of(&with, "Beside").1, place_of(&with, "Two").1);
    let (x, y) = place_of(&with, "Corner");
    assert!(x > 450.0 && y > 750.0, "{x} {y}");
}

#[test]
fn turned_and_scaled_content_takes_its_room_on_request() {
    let after = |middle: &str| {
        let json = format!(r#"{{"medu":1,"content":["One",{middle},"Two"]}}"#);
        place_of(&places(&json, 0), "Two").1
    };
    let rect = r#"{"type":"rect","width":"100pt","height":"20pt"}"#;
    let plain = after(rect);
    let turned = |reflow: bool| {
        after(&format!(
            r#"{{"type":"rotate","angle":90,"reflow":{reflow},"content":[{rect}]}}"#
        ))
    };
    assert!((turned(false) - plain).abs() < 0.01);
    assert!((turned(true) - plain - 80.0).abs() < 0.01);
    let scaled = after(&format!(
        r#"{{"type":"scale","y":"40pt","reflow":true,"content":[{rect}]}}"#
    ));
    assert!((scaled - plain - 20.0).abs() < 0.01);
}

/// What is hidden is in no part of the file, but keeps its room.
#[test]
fn hidden_content_is_not_written() {
    let shown = r#"{"medu":1,"content":["One",{"type":"block","content":["Secret"]},"Two"]}"#;
    let hidden = r#"{"medu":1,"content":["One",{"type":"hide","content":["Secret"]},"Two"]}"#;
    assert!(!page_texts(hidden)[0].contains("Secret"));
    assert_eq!(
        place_of(&places(shown, 0), "Two"),
        place_of(&places(hidden, 0), "Two")
    );
}

/// All shapes of a document with the gradients and patterns on them.
fn areas(json: &str) -> Vec<(medu::geom::Point, medu::geom::Size)> {
    use medu::paint::Paint;
    fn walk(
        frame: &Frame,
        at: medu::geom::Point,
        out: &mut Vec<(medu::geom::Point, medu::geom::Size)>,
    ) {
        for (pos, item) in &frame.items {
            let at = at + *pos;
            match item {
                Item::Group(g) => walk(&g.frame, at, out),
                Item::Text(run) => {
                    if let Paint::Gradient(_, Some((p, size))) = &run.fill {
                        out.push((at + *p, *size));
                    }
                }
                _ => {}
            }
        }
    }
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid document");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    let mut out = Vec::new();
    walk(&layout.pages[0].frame, medu::geom::Point::ZERO, &mut out);
    out
}

/// Every word of a paragraph sees the same gradient.
#[test]
fn a_gradient_on_text_spans_the_paragraph() {
    let words = "Several words in lines. ".repeat(12);
    let found = areas(&format!(
        r#"{{"medu":1,"content":[{{"type":"paragraph",
            "color":{{"gradient":"linear","stops":["red","blue"]}},
            "text":["{words}",{{"type":"strong","text":"bold"}}," and on"]}}]}}"#
    ));
    assert!(found.len() > 4, "{found:?}");
    let (at, size) = found[0];
    for (p, s) in &found {
        assert!(
            (p.x - at.x).abs() < 1e-6 && (p.y - at.y).abs() < 1e-6,
            "{found:?}"
        );
        assert_eq!(*s, size);
    }
    assert!(size.w > 300.0 && size.h > 30.0, "{size:?}");
}

/// Shapes without any extent, huge ones and transformed ones are written
/// without trouble, whatever they are painted with.
#[test]
fn odd_shapes_can_be_painted() {
    let paints = [
        r#"{"gradient":"linear","stops":["red","blue"],"angle":33}"#,
        r#"{"gradient":"linear","stops":["red","blue"],"relative":"page"}"#,
        r##"{"gradient":"radial","stops":["red","#0000ff00"],"repeat":32,"mirror":true}"##,
        r#"{"gradient":"conic","stops":["red","blue","red"],"steps":40,"center":["-100%","9000%"]}"#,
        r#"{"gradient":"linear","stops":["cmyk(0%,50%,100%,0%)","cmyk(100%,0%,0%,0%)"]}"#,
        r#"{"gradient":"conic","stops":["red",{"color":"blue","at":0},{"color":"lime","at":0}]}"#,
        r#"{"pattern":"dots","gap":1,"thickness":1,"angle":77,"relative":"page"}"#,
        r##"{"pattern":"checks","gap":"700pt","background":"#ff000080"}"##,
    ];
    let shapes = [
        r#"{"type":"line","stroke":{"paint":P,"thickness":0}}"#,
        r#"{"type":"line","length":0,"stroke":{"paint":P}}"#,
        r#"{"type":"rect","width":0,"height":0,"fill":P}"#,
        r#"{"type":"rect","width":"3000000pt","height":"1pt","fill":P,"stroke":{"paint":P}}"#,
        r#"{"type":"curve","path":"M0 0L0 0Z","fill":P}"#,
        r#"{"type":"curve","path":"M-99999 5C99999 9 5 99999 0 0","fill":P,"width":"0.001pt"}"#,
        r#"{"type":"curve","path":[],"fill":P}"#,
        r#"{"type":"polygon","points":[[0,0],[0,0]],"fill":P,"stroke":{"paint":P}}"#,
        r#"{"type":"polygon","sides":1000,"size":"1cm","fill":P}"#,
        r#"{"type":"scale","x":"0.01%","y":"10000%","content":[{"type":"rect","fill":P}]}"#,
        r#"{"type":"skew","ax":"89.9deg","content":[{"type":"rect","fill":P}]}"#,
        r#"{"type":"paragraph","text":["a",{"type":"linebreak"},"b"],"size":0.001,"color":P,"text-stroke":{"paint":P}}"#,
        r#"{"type":"paragraph","text":" ","color":P,"underline":true}"#,
    ];
    for paint in paints {
        for shape in shapes {
            let shape = shape.replace('P', paint);
            let json = format!(r#"{{"medu":1,"page":{{"fill":{paint}}},"content":[{shape}]}}"#);
            let out = medu::render_pdf(&json, &FontBook::new(), &Limits::default());
            assert!(out.is_ok(), "{json}: {:?}", out.err());
        }
    }
}

#[test]
fn wrong_shapes_say_what_is_wrong() {
    for (element, path, part) in [
        (r#"{"type":"polygon"}"#, "/content/0", "either"),
        (
            r#"{"type":"polygon","sides":2}"#,
            "/content/0/sides",
            "3 to 1000",
        ),
        (
            r#"{"type":"polygon","sides":3,"points":[[0,0],[1,1]]}"#,
            "/content/0",
            "either",
        ),
        (
            r#"{"type":"polygon","points":[[0]]}"#,
            "/content/0/points/0",
            "[x, y]",
        ),
        (r#"{"type":"curve"}"#, "/content/0", "path"),
        (
            r#"{"type":"curve","path":"M 0 0 K"}"#,
            "/content/0/path",
            "\"K\"",
        ),
        (
            r#"{"type":"curve","path":[{"line":[0,0],"move":[0,0]}]}"#,
            "/content/0/path/0",
            "exactly one",
        ),
        (
            r#"{"type":"curve","path":[{"line":[0,0],"from":[0,0]}]}"#,
            "/content/0/path/0",
            "from",
        ),
        (
            r#"{"type":"curve","view":[0,1],"path":[]}"#,
            "/content/0/view",
            "above zero",
        ),
        (
            r#"{"type":"rect","fill":{"gradient":"linear"}}"#,
            "/content/0/fill",
            "stops",
        ),
        (
            r#"{"type":"rect","fill":{"gradient":"linear","stops":["red"]}}"#,
            "/content/0/fill/stops",
            "2 to 32",
        ),
        (
            r#"{"type":"rect","fill":{"pattern":"dots","gap":"0.1pt"}}"#,
            "/content/0/fill/gap",
            "1pt",
        ),
        (
            r#"{"type":"rect","fill":{"pattern":"dots","gap":"1em"}}"#,
            "/content/0/fill/gap",
            "em",
        ),
    ] {
        let found = problems(&format!(r#"{{"medu":1,"content":[{element}]}}"#));
        assert!(
            found.iter().any(|(p, m, _)| p == path && m.contains(part)),
            "{element}: {found:?}"
        );
    }
}

#[test]
fn archives_refuse_conic_gradients_and_take_the_others() {
    let render = |kind: &str| {
        medu::render_pdf(
            &format!(
                r#"{{"medu":1,"info":{{"date":"2026-01-31"}},"pdf":{{"standard":"a-2b"}},"content":[
                {{"type":"rect","fill":{{"gradient":"{kind}","stops":["red","blue"]}}}},
                {{"type":"rect","fill":{{"pattern":"grid"}}}}]}}"#
            ),
            &FontBook::new(),
            &Limits::default(),
        )
    };
    for kind in ["linear", "radial"] {
        assert!(render(kind).is_ok(), "{kind}: {:?}", render(kind).err());
    }
    let err = render("conic").expect_err("refused").to_string();
    assert!(err.contains("conic"), "{err}");
}

/// A page break can change the paper, take the header away and count anew;
/// what is not named stays, and references show numbers as the pages do.
#[test]
fn the_page_setup_changes_within_a_document() {
    let json = r#"{"medu":1,"page":{"paper":"a5","numbering":"i","header":["HEAD"]},"content":[
        ["to ",{"type":"ref","to":"k","form":"page","supplement":""}," from ",{"type":"page-number"},"."],
        {"type":"pagebreak"},"Second.",
        {"type":"pagebreak","number":7,"page":{"numbering":"1","header":null}},
        {"type":"heading","text":"Chapter","label":"k"},
        {"type":"pagebreak","page":{"landscape":true}},["Here ",{"type":"page-number"},"."]]}"#;
    let texts = page_texts(json);
    let clean: Vec<String> = texts.iter().map(|t| t.replace('\u{2060}', "")).collect();
    assert!(clean[0].contains("to 7 from i."), "{clean:?}");
    assert!(
        clean[1].contains("HEAD") && clean[1].ends_with("ii"),
        "{clean:?}"
    );
    assert!(
        !clean[2].contains("HEAD") && clean[2].ends_with('7'),
        "{clean:?}"
    );
    assert!(clean[3].contains("Here 8."), "{clean:?}");
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid document");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    let sizes: Vec<bool> = layout
        .pages
        .iter()
        .map(|p| p.frame.size.w > p.frame.size.h)
        .collect();
    assert_eq!(sizes, [false, false, false, true]);
    let labels: Vec<_> = layout
        .pages
        .iter()
        .filter_map(|p| p.label.clone())
        .collect();
    assert_eq!(labels, ["i", "ii", "7", "8"]);
}

#[test]
fn a_wrong_page_change_is_reported_in_its_place() {
    let p = problems(r#"{"medu":1,"content":["a",{"type":"pagebreak","page":{"colums":2}},"b"]}"#);
    assert_eq!(p[0].0, "/content/1/page/colums");
}

/// What a document tells those who do not see it: the elements of all pages
/// by name, each once, indented by depth.
fn structure(json: &str) -> Vec<String> {
    use medu::frame::{Role, Tag};
    fn name(role: &Role) -> String {
        format!("{role:?}")
            .chars()
            .take_while(|c| c.is_alphanumeric())
            .collect()
    }
    fn walk(
        frame: &Frame,
        path: &[u64],
        seen: &mut std::collections::HashSet<Vec<u64>>,
        out: &mut Vec<String>,
    ) {
        for (_, item) in &frame.items {
            let Item::Group(g) = item else { continue };
            let mut path = path.to_vec();
            let mut hidden = false;
            for Tag { id, role } in &g.tags {
                if matches!(role, Role::Artifact(_)) {
                    hidden = true;
                    break;
                }
                path.push(*id);
                if seen.insert(path.clone()) {
                    out.push(format!("{}{}", " ".repeat(path.len() - 1), name(role)));
                }
            }
            if !hidden {
                walk(&g.frame, &path, seen, out);
            }
        }
    }
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).expect("valid document");
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    let (mut seen, mut out) = (std::collections::HashSet::new(), Vec::new());
    for page in &layout.pages {
        walk(&page.frame, &[], &mut seen, &mut out);
    }
    out
}

#[test]
fn elements_are_told_apart_for_those_who_do_not_see_them() {
    let found = structure(
        r#"{"medu":1,"page":{"header":["Left out"]},"content":[
        {"type":"heading","text":"Title"},"Text",
        {"type":"list","items":["one"]},
        {"type":"figure","caption":"Words","content":[{"type":"circle"}]}]}"#,
    );
    assert_eq!(
        found,
        [
            "Heading",
            "Paragraph",
            "List",
            " Item",
            "  Label",
            "  Body",
            "   Paragraph",
            "Figure",
            " Caption"
        ]
    );
}

/// A table over several pages is one table; its repeated header is told once.
#[test]
fn a_broken_table_stays_one() {
    let rows: Vec<String> = (0..80).map(|i| format!(r#"["r{i}",""]"#)).collect();
    let found = structure(&format!(
        r#"{{"medu":1,"content":[{{"type":"table","columns":["1fr","1fr"],
            "header":[["A","B"]],"rows":[{}]}}]}}"#,
        rows.join(",")
    ));
    let count = |n: &str| found.iter().filter(|f| f.trim() == n).count();
    assert_eq!(count("Table"), 1);
    assert_eq!((count("Head"), count("Rows")), (1, 1));
    assert_eq!(count("Row"), 81);
    assert_eq!(count("Cell"), 162);
}

#[test]
fn accessible_documents_need_described_pictures() {
    const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let render = |alt: &str, title: &str, standard: &str| {
        medu::render_pdf(
            &format!(
                r#"{{"medu":1,"info":{{"date":"2026-01-31"{title}}},"pdf":{{"standard":{standard}}},
                "page":{{"numbering":"1","header":[["See ",{{"type":"link","to":"https://example.com","text":"us"}}]]}},
                "content":[{{"type":"outline"}},{{"type":"heading","text":"A"}},
                {{"type":"image","src":"{PIXEL}"{alt}}},
                ["x",{{"type":"footnote","content":["note"]}}]]}}"#
            ),
            &FontBook::new(),
            &Limits::default(),
        )
    };
    let title = r#","title":"T""#;
    for alt in [r#","alt":"A pixel""#, r#","alt":"""#] {
        for standard in [r#""ua-1""#, r#"["a-2a","ua-1"]"#, r#""a-3a""#] {
            let out = render(alt, title, standard);
            assert!(out.is_ok(), "{alt} {standard}: {:?}", out.err());
        }
    }
    let refused = |alt: &str, title: &str, standard: &str| {
        render(alt, title, standard)
            .expect_err("refused")
            .to_string()
    };
    let err = refused("", title, r#""ua-1""#);
    assert!(err.contains("alt"), "{err}");
    let err = refused(r#","alt":"x""#, "", r#""ua-1""#);
    assert!(err.contains("title"), "{err}");
    let err = refused("", title, r#"["a-2b","a-3b"]"#);
    assert!(err.contains("only one"), "{err}");
}

/// The dots of a table of contents are no links of their own.
#[test]
fn a_link_in_a_line_is_one_area() {
    let out = medu::render_pdf(
        r#"{"medu":1,"content":[{"type":"outline"},{"type":"heading","text":"A"}]}"#,
        &FontBook::new(),
        &Limits::default(),
    )
    .expect("render");
    let squeezed: Vec<u8> = out
        .pdf
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let links = squeezed
        .windows(13)
        .filter(|w| *w == b"/Subtype/Link")
        .count();
    assert_eq!(links, 1);
}

// ---- attachments and electronic invoices ----

fn render_files(json: &str, files: &[(&str, &[u8])]) -> Result<medu::Rendered, medu::Error> {
    let mut set = medu::Files::new();
    for (name, data) in files {
        assert!(set.insert(*name, data.to_vec()));
    }
    medu::render(&medu::Input {
        json,
        data: None,
        fonts: &FontBook::new(),
        files: &set,
        limits: &Limits::default(),
    })
}

/// Every entry of the table of positions leads to its object, and the table
/// is where the end of the file says.
fn positions_are_right(pdf: &[u8]) {
    let find_last = |word: &str| {
        pdf.windows(word.len())
            .rposition(|w| w == word.as_bytes())
            .expect("word")
    };
    let end = std::str::from_utf8(&pdf[find_last("startxref")..]).expect("ascii");
    let table: usize = end.lines().nth(1).expect("line").parse().expect("number");
    let text = std::str::from_utf8(&pdf[table..]).expect("ascii");
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("xref"));
    let count: usize = lines.next().expect("count")[2..].parse().expect("count");
    for i in 0..count {
        let line = lines.next().expect("entry");
        if line.contains('n') {
            let at: usize = line[..10].parse().expect("position");
            assert!(
                pdf[at..].starts_with(format!("{i} 0 obj").as_bytes()),
                "object {i}"
            );
        }
    }
}

#[test]
fn files_are_attached() {
    let doc = |standard: &str, more: &str| {
        format!(
            r#"{{"medu":1,"info":{{"date":"2026-01-31"}},"pdf":{{"standard":{standard},"attachments":[
                {{"file":"data/prices.csv","relation":"data","description":"All prices"}},
                {{"file":"data:text/plain;base64,TWVkdQ==","name":"Größe.txt"{more}}}]}},"content":["x"]}}"#
        )
    };
    let files: &[(&str, &[u8])] = &[("data/prices.csv", b"a;b\n1;2\n")];
    for standard in ["[]", r#""a-3b""#, r#""a-3u""#, r#""a-4f""#] {
        let out = render_files(&doc(standard, ""), files).expect(standard);
        for part in [
            "(prices.csv)",
            "/EmbeddedFiles",
            "(All prices)",
            "/text#2Fcsv",
        ] {
            assert!(has(&out.pdf, part), "{standard}: {part}");
        }
        let related = has(&out.pdf, "/AFRelationship/Data");
        assert_eq!(related, standard != "[]", "{standard}");
        positions_are_right(&out.pdf);
        assert_eq!(out, render_files(&doc(standard, ""), files).expect("again"));
    }
    for standard in ["a-1b", "a-2b", "a-4"] {
        let err = render_files(&doc(&format!("\"{standard}\""), ""), files).expect_err(standard);
        assert!(err.to_string().contains("attachments"), "{err}");
    }
    let err = render_files(&doc("[]", ""), &[("data/price.csv", b"")]).expect_err("missing");
    assert!(err.to_string().contains("price.csv"), "{err}");
    let err = render_files(
        r#"{"medu":1,"info":{"date":"2026-01-31"},"pdf":{"standard":"a-4f"},"content":["x"]}"#,
        &[],
    )
    .expect_err("nothing attached");
    assert!(err.to_string().contains("a-4"), "{err}");
}

#[test]
fn bad_attachments_are_refused_with_their_place() {
    let limits = Limits::default();
    for attachment in [
        r#"{"file":"data:text/plain;base64,TWVkdQ=="}"#,
        r#"{"file":"a.txt","name":""}"#,
        r#"{"file":"a.txt","name":"../a.txt"}"#,
        r#"{"file":"a.txt","name":"c:\\a.txt"}"#,
        r#"{"file":"a.txt","name":".."}"#,
        r#"{"file":"a.txt","name":"a\u202etxt.exe"}"#,
        r#"{"file":"a.txt","name":"a\u0000.txt"}"#,
        r#"{"file":"a.txt","name":"FIRST.txt"}"#,
        r#"{"file":"a.txt","media_type":"text"}"#,
        r#"{"file":"a.txt","date":"yesterday"}"#,
        r#"{"name":"a.txt"}"#,
        r#"{"file":"factur-x.xml"}"#,
    ] {
        let json = format!(
            r#"{{"medu":1,"pdf":{{"e_invoice":"i.xml","attachments":[{{"file":"first.txt"}},{attachment}]}},"content":["x"]}}"#
        );
        match medu::parse(&json, &limits) {
            Err(medu::Error::Invalid(problems)) => assert!(
                problems[0].path.starts_with("/pdf/attachments/1"),
                "{attachment}: {problems:?}"
            ),
            other => panic!("{attachment}: {other:?}"),
        }
    }
    // One large file under many names does not make an endless PDF.
    let many: Vec<String> = (0..200)
        .map(|i| format!(r#"{{"file":"big","name":"{i}.bin"}}"#))
        .collect();
    let json = format!(
        r#"{{"medu":1,"pdf":{{"attachments":[{}]}},"content":["x"]}}"#,
        many.join(",")
    );
    let err = render_files(&json, &[("big", &[0; 1 << 20][..])]).expect_err("too much");
    assert!(err.to_string().contains("128 MB"), "{err}");
}

const INVOICE_XML: &str = include_str!("data/invoice-cii.xml");

#[test]
fn an_electronic_invoice() {
    let doc = |standard: &str, info: &str| {
        format!(
            r#"{{"medu":1,"lang":"de","info":{{{info}}},"pdf":{{"standard":{standard},"e_invoice":"i.xml"}},"content":[{{"type":"heading","text":"Rechnung"}}]}}"#
        )
    };
    // A title that looks like the end of the metadata changes nothing.
    let info =
        r#""date":"2026-01-31","title":"</rdf:RDF><pdfaExtension:schemas><rdf:Bag> startxref""#;
    for standard in ["[]", r#""a-3b""#, r#""a-3u""#, r#"["a-3a","ua-1"]"#] {
        for (profile, level, name, relation) in [
            (
                "urn:cen.eu:en16931:2017",
                "EN 16931",
                "factur-x.xml",
                "Alternative",
            ),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0",
                "XRECHNUNG",
                "xrechnung.xml",
                "Alternative",
            ),
            (
                "urn:factur-x.eu:1p0:minimum",
                "MINIMUM",
                "factur-x.xml",
                "Data",
            ),
        ] {
            let xml = INVOICE_XML.replace("urn:cen.eu:en16931:2017", profile);
            let out = render_files(&doc(standard, info), &[("i.xml", xml.as_bytes())])
                .unwrap_or_else(|e| panic!("{standard} {level}: {e}"));
            for part in [
                format!("<fx:ConformanceLevel>{level}</fx:ConformanceLevel>"),
                format!("<fx:DocumentFileName>{name}</fx:DocumentFileName>"),
                "<pdfaSchema:prefix>fx</pdfaSchema:prefix>".into(),
                "<pdfaid:part>3</pdfaid:part>".into(),
                format!("/AFRelationship/{relation}"),
                format!("({name})"),
            ] {
                assert!(has(&out.pdf, &part), "{standard} {level}: {part}");
            }
            positions_are_right(&out.pdf);
        }
    }
    let xml = INVOICE_XML.as_bytes();
    for (standard, info, files, word) in [
        (r#""a-2b""#, info, &[("i.xml", xml)][..], "PDF/A-3"),
        ("[]", "", &[("i.xml", xml)][..], "info.date"),
        ("[]", info, &[("i.xml", &b"<a/>"[..])][..], "not an invoice"),
        ("[]", info, &[("other.xml", xml)][..], "other.xml"),
    ] {
        let err = render_files(&doc(standard, info), files).expect_err(word);
        assert!(err.to_string().contains(word), "{err}");
    }
}

// ---- codes to scan ----

#[test]
fn codes_are_drawn_and_described() {
    let limits = Limits::default();
    let json = r##"{"medu":1,"info":{"title":"Codes","date":"2026-01-31"},"pdf":{"standard":["a-2a","ua-1"]},"content":[
        {"type":"barcode","value":"https://example.org"},
        {"type":"barcode","value":"MEDU","width":"3cm","quiet":false,"color":"navy","background":"#eee","align":"center"},
        {"type":"barcode","kind":"ean13","value":"4006381333931","height":"1cm"},
        {"type":"figure","caption":"Scan me","content":[{"type":"barcode","kind":"code128","value":"A-1","alt":"Shelf A-1"}]}
    ]}"##;
    let out = medu::render_pdf(json, &FontBook::new(), &limits).expect("codes");
    assert_eq!(out.pages, 1);
    for words in [
        "QR code: https://example.org",
        "EAN-13: 4006381333931",
        "Shelf A-1",
    ] {
        assert!(has(&out.pdf, words), "{words}");
    }
    for (bad, path) in [
        (r#"{"type":"barcode"}"#, "/content/0"),
        (r#"{"type":"barcode","value":""}"#, "/content/0/value"),
        (
            r#"{"type":"barcode","kind":"ean13","value":"4006381333932"}"#,
            "/content/0/value",
        ),
        (
            r#"{"type":"barcode","kind":"maxicode","value":"1"}"#,
            "/content/0/kind",
        ),
    ] {
        match medu::parse(&format!(r#"{{"medu":1,"content":[{bad}]}}"#), &limits) {
            Err(medu::Error::Invalid(p)) => assert_eq!(p[0].path, path, "{bad}: {p:?}"),
            other => panic!("{bad}: {other:?}"),
        }
    }
    // Many large codes from little text are stopped early.
    let json = format!(
        r#"{{"medu":1,"data":{{"t":"{}"}},"content":[{}]}}"#,
        "x".repeat(2900),
        vec![r#"{"type":"barcode","level":"low","value":"{{ t }}"}"#; 150].join(",")
    );
    let err = medu::parse(&json, &limits).expect_err("too many");
    assert!(err.to_string().contains("too many codes"), "{err}");
}

// ---- title and code ----

#[test]
fn title_and_code() {
    let json = r##"{"medu":1,"lang":"de","info":{"title":"Erste Schritte","date":"2026-01-31"},
        "pdf":{"standard":["a-2a","ua-1"]},"styles":{"code":{"size":"9pt"}},"content":[
        {"type":"title"},
        ["Der Befehl ", {"type":"code","text":"a \"b\"  c"}, " prüft."],
        {"type":"code","language":"rust","line_numbers":true,"first_line":9,"marked_lines":[10],
         "text":"fn main() {\n\tlet s = \"x\";\r\n\n}\n"}
    ]}"##;
    let text = &page_texts(json)[0];
    for part in ["Erste Schritte", "a \"b\"  c", "  let s = \"x\";"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    for number in ["9", "10", "11", "12"] {
        assert!(text.contains(number), "{number}: {text}");
    }
    // The end of line at the end is no line of its own.
    assert!(!text.contains("13"), "{text}");
    let out = medu::render_pdf(json, &FontBook::new(), &Limits::default()).expect("render");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert!(has(&out.pdf, "/S/Code"));
}

#[test]
fn title_and_code_are_checked() {
    let limits = Limits::default();
    for (bad, path) in [
        (r#"{"type":"title"}"#, "/content/0"),
        (r#"{"type":"code"}"#, "/content/0"),
        (r#"{"type":"code","text":"x","tab":0}"#, "/content/0/tab"),
        (
            r#"{"type":"code","text":"x","tab":4000000000}"#,
            "/content/0/tab",
        ),
    ] {
        match medu::parse(&format!(r#"{{"medu":1,"content":[{bad}]}}"#), &limits) {
            Err(medu::Error::Invalid(p)) => assert_eq!(p[0].path, path, "{bad}: {p:?}"),
            other => panic!("{bad}: {other:?}"),
        }
    }
    let out = medu::render_pdf(
        r#"{"medu":1,"content":[{"type":"code","language":"rustt","text":""},
            {"type":"block","width":"1pt","content":{"type":"code","line_numbers":true,"first_line":4294967295,"text":"a\nb"}}]}"#,
        &FontBook::new(),
        &limits,
    )
    .expect("render");
    assert!(out.warnings[0].contains("rust"), "{:?}", out.warnings);
}

/// A long listing runs over the pages and loses no line.
#[test]
fn code_over_pages() {
    let code: Vec<String> = (0..200).map(|i| format!("line_{i}();")).collect();
    let json = serde_json::json!({"medu":1,"content":[
        {"type":"code","language":"js","line_numbers":true,"text":code.join("\n")}]});
    let pages = page_texts(&json.to_string());
    assert!(pages.len() > 1);
    let all = pages.concat();
    for line in &code {
        assert_eq!(all.matches(line.as_str()).count(), 1, "{line}");
    }
}
