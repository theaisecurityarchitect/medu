//! One check for each defect that reviews have found, so that none returns.

use std::time::{Duration, Instant};

use medu::font::FontBook;
use medu::frame::{Frame, Item, PathItem};
use medu::geom::Transform;
use medu::layout::pages::Layout;
use medu::{Error, Limits, Rendered};

const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn layout_of(json: &str) -> Layout {
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).unwrap_or_else(|e| panic!("{e}\n{json:.300}"));
    medu::layout(&doc, &FontBook::new(), &limits).unwrap_or_else(|e| panic!("{e}\n{json:.300}"))
}

fn render(json: &str) -> Result<Rendered, Error> {
    medu::render_pdf(json, &FontBook::new(), &Limits::default())
}

/// The paths and messages of what is wrong with a document.
fn refused(json: &str) -> Vec<(String, String)> {
    match medu::parse(json, &Limits::default()) {
        Err(Error::Invalid(list)) => list.into_iter().map(|p| (p.path, p.message)).collect(),
        other => panic!("expected problems, got {other:?}"),
    }
}

fn assert_refused(json: &str, path: &str, word: &str) {
    let list = refused(json);
    assert!(
        list.iter().any(|(p, m)| p == path && m.contains(word)),
        "{path} {word}: {list:?}"
    );
}

/// Calls `f` for every item with its place on the page.
fn each(frame: &Frame, ts: Transform, f: &mut dyn FnMut(&Item, Transform)) {
    for (pos, item) in &frame.items {
        let here = ts.pre_concat(Transform::translate(pos.x, pos.y));
        f(item, here);
        if let Item::Group(g) = item {
            each(&g.frame, here.pre_concat(g.transform), f);
        }
    }
}

/// The runs of text of a page with the places they start at.
fn runs(layout: &Layout, page: usize) -> Vec<(String, f64, f64)> {
    let mut out = Vec::new();
    each(
        &layout.pages[page].frame,
        Transform::IDENTITY,
        &mut |item, ts| {
            if let Item::Text(run) = item {
                let p = ts.apply(medu::geom::Point::default());
                out.push((run.text.clone(), p.x, p.y));
            }
        },
    );
    out
}

fn text(layout: &Layout, page: usize) -> String {
    runs(layout, page).into_iter().map(|(t, _, _)| t).collect()
}

fn all_text(layout: &Layout) -> String {
    (0..layout.pages.len()).map(|p| text(layout, p)).collect()
}

fn at(runs: &[(String, f64, f64)], word: &str) -> (f64, f64) {
    let (_, x, y) = runs
        .iter()
        .find(|(t, _, _)| t.contains(word))
        .unwrap_or_else(|| panic!("{word} in {runs:?}"));
    (*x, *y)
}

/// Nothing is drawn above or below the pages.
fn assert_inside(layout: &Layout) {
    for (i, page) in layout.pages.iter().enumerate() {
        for (t, _, y) in runs(layout, i) {
            assert!(
                y > 0.0 && y < page.frame.size.h,
                "page {i}: \"{t}\" at {y} of {}",
                page.frame.size.h
            );
        }
    }
}

fn has(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

fn count(bytes: &[u8], needle: &str) -> usize {
    bytes
        .windows(needle.len())
        .filter(|w| *w == needle.as_bytes())
        .count()
}

fn words(n: usize, word: &str) -> String {
    vec![word; n].join(" ")
}

// ---- drawings, columns and transformations ----

#[test]
fn hidden_content_leaks_nowhere() {
    let json = r#"{"medu":1,"content":[{"type":"outline"},
        {"type":"hide","content":[{"type":"heading","text":"SECRETHEAD"},["x",{"type":"footnote","content":"SECRETNOTE"}]]},
        {"type":"heading","text":["Open ",{"type":"box","content":[{"type":"hide","content":["SECRET"]}]}]},
        {"type":"scale","x":"0%","content":[["y",{"type":"footnote","content":"SECRETZERO"}]]}]}"#;
    let layout = layout_of(json);
    assert!(
        !all_text(&layout).contains("SECRET"),
        "{}",
        all_text(&layout)
    );
    assert_eq!(layout.outline.len(), 1);
    let entry = &layout.outline[0];
    assert!(!entry.title.contains("SECRET") && !entry.text.contains("SECRET"));
    assert!(!format!("{:?}", layout.pages).contains("SECRET"));
}

#[test]
fn what_is_blacked_out_is_nowhere() {
    let doc = |shown: bool, name: &str| {
        serde_json::json!({ "medu": 1, "lang": "de", "content": [
            { "type": "outline" },
            { "type": "heading", "text": ["Mit ", { "type": "redact", "text": name, "shown": shown }] },
            ["a ", { "type": "redact", "reason": "Grund", "shown": shown,
                "text": ["SECRET", { "type": "footnote", "content": "SECRET" }] }],
            { "type": "redact", "shown": shown, "content": [
                { "type": "heading", "text": "SECRET" }, { "type": "table", "rows": [["SECRET"]] }] }
        ] })
        .to_string()
    };
    let layout = layout_of(&doc(false, "SECRET"));
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
    assert!(!format!("{:?}{:?}", layout.pages, layout.outline).contains("SECRET"));
    let text = all_text(&layout);
    assert!(
        text.contains("geschwärzt") && text.contains("Grund"),
        "{text}"
    );
    assert_eq!(layout.outline.len(), 1);
    // The length of a name cannot be told from the bar.
    assert_eq!(text, all_text(&layout_of(&doc(false, "SECRET Maximilian"))));
    let open = all_text(&layout_of(&doc(true, "SECRET")));
    assert!(
        open.matches("SECRET").count() >= 5 && !open.contains("geschwärzt"),
        "{open}"
    );
}

#[test]
fn a_watermark_lies_on_every_page() {
    let page = |mark: &str, more: &str| {
        layout_of(&format!(
            r#"{{"medu":1,"page":{{"watermark":{mark}}},"content":["One",{{"type":"pagebreak"{more}}},"Two"]}}"#
        ))
    };
    let on = |layout: &Layout, i: usize, first: &str| {
        let all = runs(layout, i);
        assert!(all.iter().any(|r| r.0.contains("Draft")), "page {i}");
        assert!(all[0].0.contains(first), "{first}");
    };
    for i in 0..2 {
        on(&page("\"Draft\"", ""), i, "Draft");
        on(
            &page(r#"{"text":"Draft","front":true,"size":"9pt"}"#, ""),
            i,
            ["One", "Two"][i],
        );
    }
    let gone = page("\"Draft\"", r#","page":{"watermark":null}"#);
    assert!(runs(&gone, 1).iter().all(|r| !r.0.contains("Draft")));
}

#[test]
fn turned_text_keeps_its_line_where_the_height_is_open() {
    let turned = r#"{"type":"rotate","angle":90,"reflow":true,"content":["Set this upright"]}"#;
    for json in [
        format!(r#"{{"medu":1,"content":[["a",{{"type":"box","content":[{turned}]}}]]}}"#),
        format!(r#"{{"medu":1,"content":[{{"type":"table","rows":[[[{turned}]]]}}]}}"#),
        format!(r#"{{"medu":1,"page":{{"height":"auto"}},"content":[{turned}]}}"#),
    ] {
        let layout = layout_of(&json);
        let runs = runs(&layout, 0);
        let xs: Vec<f64> = runs
            .iter()
            .filter(|(t, _, _)| !t.trim().is_empty() && t != "a")
            .map(|(_, x, _)| *x)
            .collect();
        // Turned by a right angle, one line has one x.
        assert!(
            xs.iter().all(|x| (x - xs[0]).abs() < 0.1),
            "{json}: {runs:?}"
        );
    }
}

#[test]
fn nested_scaling_is_not_exponential() {
    for kind in [
        r#"{"type":"scale","x":"90%","reflow":true,"content":["#,
        r#"{"type":"scale","x":"4cm","reflow":true,"content":["#,
        r#"{"type":"columns","balance":true,"content":["#,
    ] {
        let depth = 22;
        let json = format!(
            r#"{{"medu":1,"content":[{}"x"{}]}}"#,
            kind.repeat(depth),
            "]}".repeat(depth)
        );
        let started = Instant::now();
        layout_of(&json);
        assert!(started.elapsed() < Duration::from_secs(10), "{kind}");
    }
}

#[test]
fn drawings_are_paid_for() {
    let polygon = r#"{"type":"polygon","sides":1000,"size":1,"above":0,"below":0}"#;
    let json = format!(
        r#"{{"medu":1,"content":[{}]}}"#,
        vec![polygon; 60_000].join(",")
    );
    let err = render(&json).expect_err("too much").to_string();
    assert!(err.contains("too much room"), "{err}");
    // An outline in a style would be copied for every element.
    for key in ["path", "points"] {
        let json = format!(r#"{{"medu":1,"styles":{{"s":{{"{key}":[]}}}},"content":["x"]}}"#);
        assert!(!refused(&json).is_empty(), "{key}");
    }
}

#[test]
fn writing_the_file_has_a_time_limit() {
    let doc = medu::parse(
        &format!(
            r#"{{"medu":1,"content":[{{"type":"block","clip":true,"radius":"2pt","content":[{{"type":"scale","x":"50%","content":[{}]}}]}}]}}"#,
            vec!["\"some words\""; 2000].join(",")
        ),
        &Limits::default(),
    )
    .expect("valid");
    let layout = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
    let write = |time| {
        medu::export::pdf::export_pdf(
            &layout,
            &doc.info,
            "en",
            &doc.pdf,
            &medu::Files::new(),
            time,
        )
    };
    assert!(write(Some(Duration::from_secs(60))).is_ok());
    assert!(write(None).is_ok());
    // Stopping in the middle of open content is an error and no crash.
    let err = write(Some(Duration::ZERO)).expect_err("too slow");
    assert!(err.to_string().contains("too long"), "{err}");
}

#[test]
fn drawings_inside_a_figure_belong_to_it() {
    let doc = |alt: &str, content: &str| {
        let image = format!(r#"{{"type":"image","src":"{PIXEL}"{alt}}}"#);
        format!(
            r#"{{"medu":1,"info":{{"title":"T","date":"2026-01-31"}},"pdf":{{"standard":"ua-1"}},"content":[{{"type":"figure","content":[{}]}}]}}"#,
            content.replace('#', &image)
        )
    };
    for content in [
        "#",
        r##"[{"type":"box","content":[#]}]"##,
        r##"{"type":"list","items":[[#]]}"##,
        r##"{"type":"block","content":[[{"type":"box","content":[#]}]]}"##,
    ] {
        let out = render(&doc(r#","alt":"LOGO ALT""#, content)).expect(content);
        assert!(has(&out.pdf, "(LOGO ALT)"), "{content}");
        assert!(has(&out.pdf, "/Figure"), "{content}");
        let err = render(&doc("", content)).expect_err(content).to_string();
        assert!(err.contains("alt"), "{content}: {err}");
    }
}

#[test]
fn an_empty_description_falls_back_to_the_caption() {
    let json = format!(
        r#"{{"medu":1,"info":{{"title":"T","date":"2026-01-31"}},"pdf":{{"standard":"ua-1"}},"content":[
        {{"type":"figure","caption":"The caption","content":[{{"type":"image","src":"{PIXEL}","alt":""}}]}}]}}"#
    );
    render(&json).expect("the caption describes it");
}

#[test]
fn links_lead_to_the_right_place_in_scaled_content() {
    for (kind, reflow) in [
        (
            r#""type":"scale","x":"50%","y":"50%","origin":"top left""#,
            "false",
        ),
        (r#""type":"rotate","angle":30"#, "true"),
    ] {
        let json = format!(
            r#"{{"medu":1,"content":[{{{kind},"reflow":{reflow},"content":[
            {{"type":"space","amount":"300pt"}},"above",{{"type":"heading","text":"Deep"}}]}}]}}"#
        );
        let layout = layout_of(&json);
        let (_, y) = at(&runs(&layout, 0), "Deep");
        let pdf = render(&json).expect("render").pdf;
        let pdf = String::from_utf8_lossy(&pdf);
        let target: Vec<f64> = pdf
            .split("/XYZ")
            .nth(1)
            .expect("a bookmark")
            .split_whitespace()
            .take(2)
            .map(|n| n.trim_end_matches(']').parse().expect("number"))
            .collect();
        let top = layout.pages[0].frame.size.h - target[1];
        // Targets begin at the left edge of the page.
        assert!(
            (top - y).abs() < 25.0,
            "{kind}: {target:?} but the text is at {y}"
        );
    }
}

#[test]
fn nested_columns_balance() {
    let items: String = (0..6).map(|i| format!("\"i{i}\",")).collect();
    let json = format!(
        r#"{{"medu":1,"content":[{{"type":"columns","count":2,"balance":true,"content":[
        {{"type":"columns","count":2,"balance":true,"content":[{items}"i6","i7"]}},"a","b","c","d"]}}]}}"#
    );
    let runs = runs(&layout_of(&json), 0);
    assert!(at(&runs, "i0").0 + 20.0 < at(&runs, "i7").0, "{runs:?}");
}

#[test]
fn columns_share_open_heights() {
    let columns = r#"{"type":"columns","count":2,"content":["a0","a1","a2","a3"]}"#;
    for json in [
        format!(r#"{{"medu":1,"page":{{"height":"auto"}},"content":[{columns}]}}"#),
        format!(
            r#"{{"medu":1,"content":[{{"type":"table","columns":["8cm"],"rows":[[[{columns}]]]}}]}}"#
        ),
    ] {
        let runs = runs(&layout_of(&json), 0);
        assert!(at(&runs, "a0").0 + 50.0 < at(&runs, "a3").0, "{runs:?}");
        assert_eq!(at(&runs, "a0").1, at(&runs, "a2").1);
    }
}

#[test]
fn scaling_to_a_size_meets_it() {
    let json = format!(
        r#"{{"medu":1,"content":[{{"type":"scale","x":"113pt","reflow":true,"content":[{{"type":"rect","width":"100%","height":"1cm","fill":"red"}},"{}"]}}]}}"#,
        words(60, "word")
    );
    let layout = layout_of(&json);
    let mut wide = 0.0_f64;
    each(
        &layout.pages[0].frame,
        Transform::IDENTITY,
        &mut |item, ts| {
            if let Item::Shape(shape) = item {
                for p in &shape.path {
                    if let PathItem::Move(p) | PathItem::Line(p) = p {
                        wide = wide.max(ts.apply(*p).x);
                    }
                }
            }
        },
    );
    let left = at(&runs(&layout, 0), "word").0;
    assert!((wide - left - 113.0).abs() < 1.0, "{}", wide - left);
}

#[test]
fn changing_one_margin_keeps_the_others() {
    let json = r#"{"medu":1,"page":{"margin":{"left":"1cm","top":"1cm"}},"content":["first",
        {"type":"pagebreak","page":{"margin":{"left":"3cm"}}},"second",
        {"type":"pagebreak","page":{"margin":{"top":"2cm"}}},"third"]}"#;
    let layout = layout_of(json);
    let cm = 72.0 / 2.54;
    let (first, second, third) = (
        at(&runs(&layout, 0), "first"),
        at(&runs(&layout, 1), "second"),
        at(&runs(&layout, 2), "third"),
    );
    assert!((first.0 - cm).abs() < 1.0);
    assert!((second.0 - 3.0 * cm).abs() < 1.0);
    assert!((second.1 - first.1).abs() < 0.01, "{first:?} {second:?}");
    assert!((third.0 - 3.0 * cm).abs() < 1.0);
    assert!((third.1 - first.1 - cm).abs() < 0.01);
}

// ---- checks before rendering ----

#[test]
fn what_cannot_be_written_is_refused_by_the_check() {
    let doc = |info: &str, pdf: &str| {
        format!(r#"{{"medu":1,"info":{{{info}}},"pdf":{{{pdf}}},"content":["x"]}}"#)
    };
    let date = r#""date":"2026-01-31""#;
    let standard = "/pdf/standard";
    assert_refused(
        &doc(date, r#""standard":["a-2b","a-3b"]"#),
        standard,
        "only one",
    );
    assert_refused(&doc(date, r#""standard":"a-4f""#), standard, "attachments");
    assert_refused(
        &doc(date, r#""standard":"a-4f","e_invoice":"i.xml""#),
        standard,
        "PDF/A-3",
    );
    assert_refused(
        &doc(date, r#""standard":"a-2b","attachments":{"file":"a.txt"}"#),
        standard,
        "a-4e",
    );
    assert_refused(
        &doc(date, r#""e_invoice":"data:text/xml;base64,anVuaw==""#),
        "/pdf/e_invoice",
        "invoice",
    );
    assert_refused(&doc("", r#""standard":"a-2b""#), "/info", "info.date");
    assert_refused(&doc("", r#""e_invoice":"i.xml""#), "/info", "info.date");
    assert_refused(&doc(date, r#""standard":"ua-1""#), "/info", "info.title");
    // A single attachment has no number in its path.
    assert_refused(
        &doc(date, r#""attachments":{"file":"a.txt","name":"nul.txt"}"#),
        "/pdf/attachments",
        "nul.txt",
    );
    for good in [
        r#""standard":["a-2b","a-2b"]"#,
        r#""standard":"a-4e","attachments":{"file":"a.txt"}"#,
    ] {
        assert!(
            medu::parse(&doc(date, good), &Limits::default()).is_ok(),
            "{good}"
        );
    }
}

#[test]
fn names_of_attachments_do_not_mislead() {
    let doc = |name: &str| {
        serde_json::json!({"medu":1,"pdf":{"attachments":[{"file":"a","name":name}]},"content":["x"]})
            .to_string()
    };
    for bad in [
        "CON",
        "nul.txt",
        "Com1.pdf",
        "LPT².x",
        "a\u{ad}.txt",
        "a\u{180e}b",
        "\u{115f}",
        "a\u{e0041}",
        "a\u{fffe}",
        "a\u{3000}b",
        "a\u{a0}b",
        "a\u{2066}b",
        "a\u{e000}",
    ] {
        assert_refused(&doc(bad), "/pdf/attachments/0", "attachment");
    }
    assert_refused(
        &doc(&format!("invoice.pdf{}.exe", " ".repeat(80))),
        "/pdf/attachments/0",
        "attachment",
    );
    for good in [
        "Größe 1.txt",
        "価格表.csv",
        "company.txt",
        "console.log",
        "com.txt",
        "com10.x",
    ] {
        assert!(
            medu::parse(&doc(good), &Limits::default()).is_ok(),
            "{good}"
        );
    }
}

#[test]
fn dates_exist() {
    let doc = |date: &str| format!(r#"{{"medu":1,"info":{{"date":"{date}"}},"content":["x"]}}"#);
    for bad in [
        "2026-02-31",
        "2026-02-29",
        "2100-02-29",
        "2026-04-31",
        "2026-13-01",
        "2026-01-00",
    ] {
        assert!(!refused(&doc(bad)).is_empty(), "{bad}");
    }
    for good in ["2026-02-28", "2028-02-29", "2000-02-29", "2026-12-31"] {
        assert!(
            medu::parse(&doc(good), &Limits::default()).is_ok(),
            "{good}"
        );
    }
}

#[test]
fn accessible_documents_skip_no_heading() {
    let doc = |levels: &[u8], standard: &str| {
        let content: Vec<String> = levels
            .iter()
            .map(|l| format!(r#"{{"type":"heading","level":{l},"text":"Level {l}"}}"#))
            .collect();
        format!(
            r#"{{"medu":1,"info":{{"title":"T","date":"2026-01-31"}},"pdf":{{"standard":{standard}}},"content":[{}]}}"#,
            content.join(",")
        )
    };
    for good in [&[1, 2, 3, 1, 2][..], &[1, 1]] {
        render(&doc(good, r#""ua-1""#)).expect("no level is missing");
    }
    for (bad, name) in [
        (&[1, 4][..], "Level 4"),
        (&[2], "Level 2"),
        (&[1, 2, 1, 3], "Level 3"),
    ] {
        let err = render(&doc(bad, r#""ua-1""#))
            .expect_err("skips")
            .to_string();
        assert!(err.contains(name), "{err}");
        render(&doc(bad, "[]")).expect("only a matter of ua-1");
    }
}

#[test]
fn a_link_in_a_header_is_one_for_each_page() {
    let json = r#"{"medu":1,"page":{"header":[[{"type":"link","to":"https://example.com","text":["one ",{"type":"strong","text":"two"}," three"]}]]},
        "content":["a",{"type":"pagebreak"},"b"]}"#;
    let out = render(json).expect("render");
    let squeezed: Vec<u8> = out
        .pdf
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    assert_eq!(count(&squeezed, "/Subtype/Link"), 2);
    assert_eq!(count(&squeezed, "(onetwothree)"), 2);
}

// ---- references, notes and limits ----

#[test]
fn leaders_are_paid_for() {
    let line = r#"["x",{"type":"repeat","content":"."}]"#;
    let json = format!(
        r#"{{"medu":1,"size":"0.2pt","page":{{"width":"5000mm","height":"5000mm","margin":0}},"content":[{}]}}"#,
        vec![line; 3000].join(",")
    );
    let started = Instant::now();
    let err = render(&json).expect_err("too much").to_string();
    assert!(err.contains("too much room"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(45));
}

#[test]
fn unknown_references_stay_cheap() {
    let heads: Vec<String> = (0..1500)
        .map(|i| {
            format!(
                r#"{{"type":"heading","text":"h","label":"lab{i:05}{}"}}"#,
                "y".repeat(49)
            )
        })
        .collect();
    let refs: Vec<String> = (0..2500)
        .map(|i| format!(r#"{{"type":"ref","to":"q{i:05}{}"}}"#, "z".repeat(51)))
        .collect();
    let json = format!(
        r#"{{"medu":1,"content":[{},[{}]]}}"#,
        heads.join(","),
        refs.join(",")
    );
    let started = Instant::now();
    let layout = layout_of(&json);
    assert!(started.elapsed() < Duration::from_secs(25));
    let size: usize = layout.warnings.iter().map(String::len).sum();
    assert!(layout.warnings.len() <= 101 && size < 600_000, "{size}");
}

#[test]
fn notes_from_a_long_table_stay_on_the_pages() {
    let rows: Vec<String> = (0..120)
        .map(|i| format!(r#"[["cell {i}",{{"type":"footnote","content":"note <{i}>"}}],"x"]"#))
        .collect();
    let layout = layout_of(&format!(
        r#"{{"medu":1,"content":[{{"type":"table","columns":2,"rows":[{}]}}]}}"#,
        rows.join(",")
    ));
    assert_inside(&layout);
    let text = all_text(&layout);
    let mut last = 0;
    for i in 0..120 {
        let note = format!("note <{i}>");
        assert_eq!(text.matches(&note).count(), 1, "{note}");
        let place = text.find(&note).expect("there");
        assert!(place > last || i == 0, "{note} is out of order");
        last = place;
    }
}

#[test]
fn a_long_note_goes_on_over_pages() {
    let long: Vec<String> = (0..4000).map(|i| format!("w{i}.")).collect();
    let layout = layout_of(&format!(
        r#"{{"medu":1,"content":[["Start",{{"type":"footnote","content":"{}"}}," after."]]}}"#,
        long.join(" ")
    ));
    assert!(layout.pages.len() > 2);
    assert_inside(&layout);
    // It begins on the page of its number, and nothing is lost.
    let first = text(&layout, 0);
    assert!(first.contains("Start") && first.contains("w0."), "{first}");
    let all = all_text(&layout);
    for word in &long {
        assert!(all.contains(word.as_str()), "{word}");
    }
    // Even a page with hardly any room ends.
    layout_of(
        r#"{"medu":1,"page":{"width":"50pt","height":"12pt","margin":0},"content":[["a",{"type":"footnote","content":"n1"}," b",{"type":"footnote","content":"n2"}]]}"#,
    );
}

/// A long note leaves room for the lines that must not be torn from the one
/// that calls it.
#[test]
fn a_long_note_leaves_no_single_line() {
    let long = words(1500, "note");
    let note = format!(r#"{{"type":"footnote","content":"{long}"}}"#);
    for above in 0..40 {
        let above = f64::from(above) * 12.0;
        let space = format!(r#"{{"type":"space","amount":"{above}pt"}}"#);
        let layout = layout_of(&format!(
            r#"{{"medu":1,"page":{{"paper":"a5"}},"content":["top",{space},["Body",{note}," {}"]]}}"#,
            words(120, "body")
        ));
        assert_inside(&layout);
        let mut lines: Vec<i64> = runs(&layout, 0)
            .iter()
            .filter(|(t, _, _)| t.contains("body"))
            .map(|(_, _, y)| (y * 10.0) as i64)
            .collect();
        lines.dedup();
        assert_ne!(lines.len(), 1, "a single line at {above}");
        let layout = layout_of(&format!(
            r#"{{"medu":1,"page":{{"paper":"a5"}},"content":["top",{space},{{"type":"heading","text":["Title",{note}," {}"]}},"end"]}}"#,
            words(30, "title")
        ));
        let pages = (0..layout.pages.len())
            .filter(|p| text(&layout, *p).contains("title"))
            .count();
        assert_eq!(pages, 1, "a torn heading at {above}");
    }
}

/// What is measured or found for one thing is never used for another.
#[test]
fn tables_in_headings_have_their_own_widths() {
    let heading = |text: &str| {
        format!(
            r#"{{"type":"heading","text":[{{"type":"box","content":[{{"type":"table","columns":["auto"],"rows":[["{text}"]]}}]}}]}}"#
        )
    };
    let (narrow, wide) = (heading("i"), heading(&"W".repeat(30)));
    let width = |json: &str, index: usize| {
        let layout = layout_of(json);
        let mut found = Vec::new();
        each(
            &layout.pages[0].frame,
            Transform::IDENTITY,
            &mut |item, _| {
                if let Item::Shape(shape) = item {
                    let xs = shape.path.iter().filter_map(|p| match p {
                        PathItem::Move(p) | PathItem::Line(p) => Some(p.x),
                        _ => None,
                    });
                    let (lo, hi) = xs.fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
                    if hi - lo > 2.0 {
                        found.push(hi - lo);
                    }
                }
            },
        );
        let half = found.len() / 2;
        assert!(half > 0);
        found[index * half..(index + 1) * half]
            .iter()
            .fold(0.0_f64, |a, b| a.max(*b))
    };
    let doc = |a: &str, b: &str| format!(r#"{{"medu":1,"content":[{a},{b}]}}"#);
    let (small, large) = (
        width(&doc(&narrow, &wide), 0),
        width(&doc(&narrow, &wide), 1),
    );
    assert!(small < 50.0 && large > 200.0, "{small} {large}");
    let (large, small) = (
        width(&doc(&wide, &narrow), 0),
        width(&doc(&wide, &narrow), 1),
    );
    assert!(small < 50.0 && large > 200.0, "{small} {large}");
}

#[test]
fn every_missing_font_is_reported() {
    for before in 0..12 {
        for kind in ["paragraph", "span", "box"] {
            let one = |font: &str| match kind {
                "paragraph" => format!(r#"{{"type":"paragraph","font":"{font}","text":"a"}}"#),
                "span" => format!(r#"[{{"type":"span","font":"{font}","text":"a"}}]"#),
                _ => format!(r#"[{{"type":"box","font":"{font}","content":["a"]}}]"#),
            };
            let mut items = vec![one("Libertinus Serif"); before];
            items.push(one("Nope Font"));
            let json = format!(r#"{{"medu":1,"content":[{}]}}"#, items.join(","));
            if medu::parse(&json, &Limits::default()).is_err() {
                assert_eq!(kind, "box");
                continue;
            }
            let layout = layout_of(&json);
            assert!(
                layout.warnings.iter().any(|w| w.contains("Nope Font")),
                "{kind} after {before}"
            );
        }
    }
}

#[test]
fn headings_and_figures_in_quotes_and_notes_are_numbered() {
    let layout = layout_of(
        r#"{"medu":1,"content":[{"type":"outline"},{"type":"outline","target":"figure","title":"Figures"},{"type":"pagebreak"},
        {"type":"quote","block":true,"quotes":true,"content":[["first ",{"type":"box","content":[{"type":"heading","text":"InQuote","numbering":"1.","label":"hq"},{"type":"figure","label":"fq","caption":"cap in quote","content":["F"]}]}]]},
        [{"type":"ref","to":"hq"}," p ",{"type":"ref","to":"hq","form":"page"}," / ",{"type":"ref","to":"fq","form":"page"}],
        ["note",{"type":"footnote","content":[{"type":"box","content":[{"type":"figure","caption":"cap in note","content":["G"]}]}]}],
        {"type":"figure","caption":"plain","content":["P"]}]}"#,
    );
    let body: String = text(&layout, 1).split_whitespace().collect();
    assert!(body.contains("1.InQuote"), "{body}");
    assert!(body.contains("ppage2/page2"), "{body}");
    for (n, caption) in [(1, "capinquote"), (2, "capinnote"), (3, "plain")] {
        assert!(body.contains(&format!("Figure{n}:{caption}")), "{body}");
    }
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
}

#[test]
fn the_contents_repeat_no_notes_and_take_no_page_numbers() {
    let layout = layout_of(
        r#"{"medu":1,"content":[{"type":"outline"},{"type":"pagebreak"},
        {"type":"heading","text":["Title ",{"type":"quote","content":["quoted",{"type":"footnote","content":"NOTE OF HEADING"}]}," on ",{"type":"page-number"}]},"body"]}"#,
    );
    let (contents, body) = (text(&layout, 0), text(&layout, 1));
    assert!(
        !contents.contains("NOTE") && !contents.contains("quoted1"),
        "{contents}"
    );
    assert!(body.contains("NOTE OF HEADING"), "{body}");
    assert!(body.contains("on 2"), "{body}");
}

#[test]
fn notes_without_a_place_are_reported_and_others_kept() {
    let layout = layout_of(
        r#"{"medu":1,"page":{"header":[["Head",{"type":"footnote","content":"header note"}]]},"content":[["Body",{"type":"footnote","content":"body note"}]]}"#,
    );
    assert!(
        layout.warnings.iter().any(|w| w.contains("footnote")),
        "{:?}",
        layout.warnings
    );
    assert!(text(&layout, 0).contains("body note"));
    let layout = layout_of(
        r#"{"medu":1,"content":[{"type":"outline","title":["C",{"type":"footnote","content":"title note"}]},
        {"type":"quote","block":true,"attribution":["A",{"type":"footnote","content":"source note"}],"content":["q"]},
        {"type":"heading","text":"H"}]}"#,
    );
    let text = all_text(&layout);
    assert!(
        text.contains("title note") && text.contains("source note"),
        "{text}"
    );
}

#[test]
fn notes_within_notes_are_all_printed() {
    let layout = layout_of(
        r#"{"medu":1,"content":[["A",{"type":"footnote","content":["outer ",{"type":"footnote","content":"inner direct"}," tail"]}," B",{"type":"footnote","content":"second"}," C",{"type":"footnote","content":["third ",{"type":"quote","content":["q",{"type":"footnote","content":"inner in quote"}]}]}," D",{"type":"footnote","content":"last"}]]}"#,
    );
    let text = all_text(&layout);
    for note in [
        "outer",
        "inner direct",
        "second",
        "third",
        "inner in quote",
        "last",
    ] {
        assert_eq!(text.matches(note).count(), 1, "{note}: {text}");
    }
}

#[test]
fn check_and_render_agree_on_the_depth() {
    let limits = Limits::default();
    for (open, close) in [
        (r#"{"type":"figure","content":["f"],"caption":["#, "]}"),
        (r#"{"type":"figure","content":["#, "]}"),
        (r#"{"type":"footnote","content":["#, "]}"),
        (r#"{"type":"box","content":["#, "]}"),
        (r#"{"type":"heading","text":["#, "]}"),
        (
            r#"{"type":"box","content":[{"type":"figure","caption":["#,
            "]}]}",
        ),
    ] {
        let mut reached = 0;
        for depth in 1..=limits.max_depth + 1 {
            let json = format!(
                r#"{{"medu":1,"content":[[{}"x"{}]]}}"#,
                open.repeat(depth),
                close.repeat(depth)
            );
            if medu::parse(&json, &limits).is_ok() {
                reached = depth;
            }
        }
        // All depths the check allows are rendered, of which the deepest
        // tells the most.
        for depth in [reached / 2, reached].into_iter().filter(|d| *d > 0) {
            let json = format!(
                r#"{{"medu":1,"content":[[{}"x"{}]]}}"#,
                open.repeat(depth),
                close.repeat(depth)
            );
            render(&json).unwrap_or_else(|e| panic!("{open} at {depth}: {e}"));
        }
        assert!(reached > 10, "{open}: {reached}");
    }
    // A table of contents within a heading does not contain itself.
    render(r#"{"medu":1,"content":[{"type":"heading","text":["H",{"type":"box","content":[{"type":"outline"}]}]}]}"#)
        .expect("ends");
}

#[test]
fn a_repeated_note_is_charged_once() {
    let layout = layout_of(
        r#"{"medu":1,"content":["a","a",["a",{"type":"repeat","content":[{"type":"footnote","content":"note in repeat"}]}]]}"#,
    );
    assert_eq!(layout.pages.len(), 1);
    assert_eq!(text(&layout, 0).matches("note in repeat").count(), 1);
}

#[test]
fn notes_of_a_caption_on_top_come_first() {
    let layout = layout_of(
        r#"{"medu":1,"content":[{"type":"figure","caption-position":"top","caption":["Cap",{"type":"footnote","content":"caption note"}],"content":[["Content",{"type":"footnote","content":"content note"}]]}]}"#,
    );
    let text: String = text(&layout, 0).split_whitespace().collect();
    assert!(text.contains("Cap1") && text.contains("Content2"), "{text}");
    assert!(text.find("captionnote") < text.find("contentnote"));
}

#[test]
fn a_figure_is_no_heading_whatever_its_kind() {
    let layout = layout_of(
        r#"{"medu":1,"content":[{"type":"outline"},{"type":"pagebreak"},{"type":"heading","text":"Real"},{"type":"figure","kind":"heading","caption":"Fake","content":["f"]}]}"#,
    );
    let contents = text(&layout, 0);
    assert!(
        contents.contains("Real") && !contents.contains("Fake"),
        "{contents}"
    );
    assert_eq!(layout.outline.iter().filter(|e| !e.figure).count(), 1);
}

#[test]
fn tables_can_be_referred_to() {
    let layout = layout_of(
        r#"{"medu":1,"content":[{"type":"table","label":"t1","rows":[["a"]]},[{"type":"ref","to":"t1","form":"page"}],[{"type":"link","to":"t1","text":"go"}]]}"#,
    );
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
    assert!(!all_text(&layout).contains("?"));
}

// ---- the third review ----

/// Where texts are, as (page, text, y), without blanks at the ends.
fn places(json: &str) -> Vec<(usize, String, f64)> {
    let layout = layout_of(json);
    let mut out = Vec::new();
    for page in 0..layout.pages.len() {
        for (text, _, y) in runs(&layout, page) {
            out.push((page, text.trim().to_owned(), y));
        }
    }
    out
}

/// The one place of a text.
fn place(all: &[(usize, String, f64)], text: &str) -> (usize, f64) {
    let found: Vec<_> = all.iter().filter(|(_, t, _)| t.contains(text)).collect();
    assert_eq!(found.len(), 1, "{text}: {all:?}");
    (found[0].0, found[0].2)
}

/// The foot of the text on a page of A4 with the default margins.
const FOOT: f64 = 841.89 - 70.0;

#[test]
fn space_after_a_note_does_not_push_it_off_the_page() {
    for amount in ["8cm", "1cm", "3cm", "40cm"] {
        let all = places(&format!(
            r#"{{"medu":1,"content":["Top",{{"type":"space","amount":"20cm"}},["Body",{{"type":"footnote","content":"THENOTE"}}],{{"type":"space","amount":"{amount}"}}]}}"#
        ));
        let (page, y) = place(&all, "THENOTE");
        assert_eq!(page, 0);
        assert!((FOOT - 12.0..FOOT + 1.0).contains(&y), "{amount}: {y}");
    }
}

#[test]
fn columns_low_on_a_page_do_not_overflow_it() {
    for (space, content) in [
        (
            "18cm",
            r#"{"type":"rect","height":"12cm","content":[{"type":"space","amount":"11cm"},"BOTTOM"]},"b""#,
        ),
        ("24.5cm", r#""one","two","three","BOTTOM""#),
        (
            "24.9cm",
            r#""one",{"type":"rect","height":"2cm","content":["BOTTOM"]}"#,
        ),
        (
            "24cm",
            r#"{"type":"table","rows":[["one"],["two"],["BOTTOM"]]}"#,
        ),
    ] {
        let all = places(&format!(
            r#"{{"medu":1,"content":[{{"type":"space","amount":"{space}"}},{{"type":"columns","content":[{content}]}}]}}"#
        ));
        place(&all, "BOTTOM");
        for (_, text, y) in &all {
            assert!(*y < FOOT + 1.0, "{space}: {text} at {y}");
        }
    }
}

#[test]
fn a_block_that_is_too_high_is_drawn_once() {
    let block = r#"{"type":"rect","height":"30cm","content":["ONLYONCE"]}"#;
    for content in [
        format!(r#"{{"type":"table","rows":[[[{block}]]]}}"#),
        format!(r#"{{"type":"list","items":[[{block}],"after"]}}"#),
        format!(
            r#"{{"type":"table","header":[["h"]],"footer":[["f"]],"rows":[["x"],[[{block}]],["y"]]}}"#
        ),
    ] {
        place(
            &places(&format!(r#"{{"medu":1,"content":[{content}]}}"#)),
            "ONLYONCE",
        );
    }
}

#[test]
fn padding_takes_a_heading_along() {
    let all = places(
        r#"{"medu":1,"content":["Top",{"type":"space","amount":"23cm"},{"type":"heading","text":"HEAD"},{"type":"pad","padding":"1cm","content":["PADDED"]}]}"#,
    );
    assert_eq!(place(&all, "HEAD").0, 1);
    assert_eq!(place(&all, "PADDED").0, 1);
    // A long note in front of it stays on the page.
    let layout = layout_of(&format!(
        r#"{{"medu":1,"content":[["a",{{"type":"footnote","content":"{}"}}],{{"type":"pad","padding":"3cm","content":["PADDED"]}}]}}"#,
        words(3000, "word")
    ));
    assert_eq!(all_text(&layout).matches("word").count(), 3000);
    for page in 0..layout.pages.len() {
        for (text, _, y) in runs(&layout, page) {
            assert!(y < FOOT + 1.0, "{page}: {text} at {y}");
        }
    }
}

#[test]
fn a_block_waits_until_carried_notes_leave_room() {
    let layout = layout_of(&format!(
        r#"{{"medu":1,"page":{{"width":"200pt","height":"200pt","margin":"20pt"}},"content":[["a",{{"type":"footnote","content":"{}"}}],{{"type":"colbreak"}},{{"type":"rect","height":"150pt","content":["BLOCK"]}}]}}"#,
        words(700, "word")
    ));
    assert_eq!(all_text(&layout).matches("word").count(), 700);
    assert!(all_text(&layout).contains("BLOCK"));
    for page in 0..layout.pages.len() {
        for (text, _, y) in runs(&layout, page) {
            assert!(y < 181.0, "{page}: {text} at {y}");
        }
    }
}

#[test]
fn long_input_takes_no_more_than_its_length() {
    let started = Instant::now();
    // Numbers side by side.
    let code = format!(
        r#"{{"medu":1,"content":[{{"type":"code","language":"rust","text":"{}"}}]}}"#,
        "1..".repeat(40_000)
    );
    let _ = render(&code);
    // A note over very many pages.
    let note = format!(
        r#"{{"medu":1,"content":[["a",{{"type":"footnote","content":"{}"}}]]}}"#,
        "a\\n".repeat(10_000)
    );
    render(&note).expect("a long note");
    // Attributes and name spaces.
    let xml = |root: String, inside: &str| {
        format!(
            "<r:CrossIndustryInvoice xmlns:r=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\"{root}>{inside}</r:CrossIndustryInvoice>"
        )
    };
    let nested: String = (0..60_000)
        .map(|i| format!("<a xmlns:n{i}=\"u{i}\">"))
        .collect();
    let many = |name: &str| {
        (0..200_000)
            .map(|i| format!(" {name}{i}=\"u{i}\""))
            .collect::<String>()
    };
    for bad in [
        xml(many("a"), ""),
        xml(many("xmlns:n"), ""),
        xml(String::new(), &nested),
    ] {
        let err = medu::export::einvoice::profile_of(bad.as_bytes()).expect_err("too much");
        assert!(err.contains("intricate"), "{err}");
    }
    // What looks like attributes in a comment or a text is none.
    let fine = xml(
        String::new(),
        &format!(
            "<!-- <a {0}> --><![CDATA[<a {0}>]]><b c='{0}>'/>",
            "a=1 ".repeat(1000)
        ),
    );
    let err = medu::export::einvoice::profile_of(fine.as_bytes()).expect_err("no profile");
    assert!(err.contains("does not name"), "{err}");
    // More codes than a document may have.
    let one = format!(r#"{{"type":"barcode","value":"{}"}}"#, "x".repeat(2000));
    let codes = format!(r#"{{"medu":1,"content":[{}]}}"#, vec![one; 5000].join(","));
    assert!(medu::parse(&codes, &Limits::default()).is_err());
    assert!(
        started.elapsed() < Duration::from_secs(40),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn impossible_standards_are_found_by_the_check() {
    for (pdf, good) in [
        (r#"{"standard":["a-4","ua-1"]}"#, false),
        (r#"{"standard":"ua-1","version":"2.0"}"#, false),
        (r#"{"standard":"a-1b","version":"1.7"}"#, false),
        (r#"{"standard":["a-2a","ua-1"]}"#, true),
    ] {
        let json = format!(
            r#"{{"medu":1,"info":{{"title":"T","date":"2026-01-31"}},"pdf":{pdf},"content":["x"]}}"#
        );
        if good {
            render(&json).expect(pdf);
        } else {
            assert_refused(&json, "/pdf/standard", "do not go together");
        }
    }
}

#[test]
fn the_most_a_code_holds_is_told_right() {
    let code = |value: &str| {
        let json = format!(
            r#"{{"medu":1,"content":[{{"type":"barcode","level":"low","value":"{value}"}}]}}"#
        );
        medu::parse(&json, &Limits::default())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    for (one, most) in [("1", 7089), ("A", 4296), ("a", 2953)] {
        code(&one.repeat(most)).expect(one);
        let err = code(&one.repeat(most + 1)).expect_err(one);
        assert!(err.contains(&format!("{most} fit")), "{err}");
    }
}

/// A document with one formula.
fn formula(part: &str) -> String {
    format!(r#"{{"medu":1,"content":[{{"type":"equation","formula":{part}}}]}}"#)
}

#[test]
fn numbers_in_formulas_are_written_out() {
    for (number, written) in [
        ("0.00000015", "0.00000015"),
        ("1.5e30", "1.5·1030"),
        ("-2e-20", "−2·10−20"),
        ("250", "250"),
    ] {
        let shown: String = text(&layout_of(&formula(number)), 0)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert_eq!(shown, written, "{number}");
    }
}

#[test]
fn formulas_from_parts_have_a_limit() {
    for part in [
        format!("\"{}\"", "x".repeat(200_000)),
        format!("[{}1]", "1,".repeat(200_000)),
    ] {
        let list = refused(&formula(&part));
        assert_eq!(list.len(), 1, "{list:?}");
        assert!(list[0].1.contains("at most 100000"), "{list:?}");
    }
    let one = format!(r#"{{"type":"equation","tex":"{}"}},"#, "x".repeat(99_000));
    let json = format!(r#"{{"medu":1,"content":[{}"x"]}}"#, one.repeat(12));
    let list = refused(&json);
    assert!(list[0].1.contains("too many signs"), "{list:?}");
}

#[test]
fn what_is_said_about_lines_is_never_lost() {
    let lines = r#"{"type":"lines","rows":[{"cells":["a"],"label":"q"}]}"#;
    assert_refused(
        &formula(&format!(r#"["x",{lines}]"#)),
        "/content/0/formula",
        "only the lines of the whole formula",
    );
    assert_refused(
        &formula(&lines.replace("\"q\"", "\" \"")),
        "/content/0/formula/rows/0/label",
        "empty",
    );
}

#[test]
fn tiles_and_patterns_are_paints_wherever_paints_stand() {
    for paint in [
        r#"{"tile":["x"],"width":"5pt"}"#,
        r##"{"pattern":"dots","color":"#f00"}"##,
        r##"{"gradient":"linear","stops":["#f00","#00f"]}"##,
    ] {
        let json = format!(
            r#"{{"medu":1,"content":[{{"type":"table","fill":{paint},"rows":[["a"]]}},{{"type":"paragraph","highlight":{paint},"text":"b"}}]}}"#
        );
        assert!(render(&json).expect(paint).warnings.is_empty());
    }
}

#[test]
fn equal_tiles_count_once() {
    let one = r#"{"type":"rect","width":"3mm","height":"1mm","fill":{"tile":["o"]}},"#;
    let json = format!(r#"{{"medu":1,"content":[{}"x"]}}"#, one.repeat(1500));
    render(&json).expect("one tile");
    assert_refused(
        r#"{"medu":1,"content":[{"type":"rect","fill":{"tile":[["p. ",{"type":"page_number"}]]}}]}"#,
        "/content/0/fill/tile",
        "every page",
    );
}

#[test]
fn only_what_more_room_would_heal_is_made_smaller() {
    let word = "Donaudampfschifffahrtsgesellschaft";
    let size = |content: &str| {
        let json = format!(
            r#"{{"medu":1,"page":{{"width":"200pt","height":"200pt","margin":"10pt"}},"content":[{{"type":"fit","content":[{content},"next"]}}]}}"#
        );
        let mut scale = 0.0;
        each(
            &layout_of(&json).pages[0].frame,
            Transform::IDENTITY,
            &mut |item, ts| {
                if let Item::Text(run) = item
                    && run.text == "next"
                {
                    scale = ts.sx;
                }
            },
        );
        scale
    };
    let fixed = format!(r#"{{"type":"box","width":"30pt","content":["{word}"]}}"#);
    assert_eq!(size(&fixed), 1.0);
    let table = format!(r#"{{"type":"table","columns":["30pt","1fr"],"rows":[["{word}","b"]]}}"#);
    assert_eq!(size(&table), 1.0);
    let clipped = format!(r#"{{"type":"block","clip":true,"content":["{word}{word}"]}}"#);
    assert_eq!(size(&clipped), 1.0);
    let long = format!("\"{word}{word}\"");
    assert!(size(&long) < 0.9);
    let wide =
        r#"{"type":"equation","numbering":"(1)","tex":"a+b+c+d+e+f+g+h+i+j+k+l+m+n+o+p+q+r"}"#;
    assert!(size(wide) < 0.9);
    let plain = wide.replace(r#""numbering":"(1)","#, "");
    // Nobody is told about versions that were only tried.
    let json = format!(
        r#"{{"medu":1,"page":{{"width":"200pt","height":"200pt","margin":"10pt"}},"content":[{{"type":"choose","options":[[{plain}],["short"]]}}]}}"#
    );
    let layout = layout_of(&json);
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
    assert_eq!(all_text(&layout), "short");
}

#[test]
fn only_the_line_that_is_too_wide_has_its_number_below() {
    let json = r#"{"medu":1,"page":{"width":"200pt","height":"200pt","margin":"10pt"},"content":[
        {"type":"equation","number_lines":true,"tex":"a &= b \\\\ c &= d+e+f+g+h+i+j+k+l+m+n+o \\\\ u &= v"}]}"#;
    let runs = runs(&layout_of(json), 0);
    let of = |text: &str| {
        let found = runs.iter().find(|(t, ..)| t.contains(text));
        found.unwrap_or_else(|| panic!("{text}: {runs:?}")).2
    };
    assert!((of("𝑎") - of("1")).abs() < 0.1);
    assert!(of("2") > of("𝑐") + 5.0);
    assert!((of("𝑢") - of("3")).abs() < 0.1);
}

#[test]
fn cells_over_several_rows_keep_their_sides() {
    let json = r##"{"medu":1,"content":[{"type":"table","columns":2,"row_gutter":"6pt","column_gutter":"6pt","stroke":"1pt #000000",
        "rows":[[{"type":"cell","rowspan":3,"content":["a"]},"b"],["c"],["d"]]}]}"##;
    let mut tall = 0;
    each(
        &layout_of(json).pages[0].frame,
        Transform::IDENTITY,
        &mut |item, _| {
            if let Item::Shape(shape) = item
                && let [PathItem::Move(a), PathItem::Line(b)] = shape.path.as_slice()
                && b.y - a.y > 50.0
            {
                tall += 1;
            }
        },
    );
    assert_eq!(tall, 2);
}

#[test]
fn numbers_of_turned_lines_have_their_size() {
    let json = r#"{"medu":1,"line_numbers":true,"content":[
        {"type":"rotate","angle":90,"reflow":true,"content":["one"]},"two"]}"#;
    let mut sizes = Vec::new();
    each(
        &layout_of(json).pages[0].frame,
        Transform::IDENTITY,
        &mut |item, _| {
            if let Item::Text(run) = item
                && matches!(run.text.as_str(), "1" | "2")
            {
                sizes.push(run.size);
            }
        },
    );
    assert_eq!(sizes.len(), 2);
    assert_eq!(sizes[0], sizes[1]);
}

/// Other programs call the space between things by other names.
#[test]
fn the_space_between_things_is_named() {
    for (what, hint) in [
        (
            r#"{"type":"grid","gap":"1cm","rows":[["a"]]}"#,
            "\"column_gutter\" and \"row_gutter\"",
        ),
        (
            r#"{"type":"table","gutter":"1cm","rows":[["a"]]}"#,
            "column_gutter",
        ),
        (
            r#"{"type":"stack","gap":"1cm","items":["a"]}"#,
            "write \"spacing\"",
        ),
        (
            r#"{"type":"columns","gap":"1cm","content":["a"]}"#,
            "write \"gutter\"",
        ),
    ] {
        let doc = format!(r#"{{"medu":1,"content":[{what}]}}"#);
        let e = medu::parse(&doc, &medu::Limits::default()).unwrap_err();
        assert!(e.to_string().contains(hint), "{e}");
    }
}
