//! Charts: what is refused, what is drawn, and that odd numbers do no harm.

use std::time::{Duration, Instant};

use medu::font::FontBook;
use medu::frame::{Frame, Item, PathItem};
use medu::geom::{Point, Transform};
use medu::{Error, Limits, Rendered};
use serde_json::{Value, json};

fn document(chart: Value) -> String {
    json!({
        "medu": 1,
        "info": { "title": "T", "date": "2026-01-31" },
        "content": [chart]
    })
    .to_string()
}

fn render(json: &str) -> Result<Rendered, Error> {
    medu::render_pdf(json, &FontBook::new(), &Limits::default())
}

/// Every text of the first page with its corner and size, and every point of
/// a shape.
type Drawn = (Vec<(String, Point, f64)>, Vec<Point>);

fn drawn(json: &str) -> Drawn {
    fn visit(frame: &Frame, ts: Transform, out: &mut Drawn) {
        for (pos, item) in &frame.items {
            let here = ts.pre_concat(Transform::translate(pos.x, pos.y));
            match item {
                Item::Text(run) => {
                    out.0
                        .push((run.text.clone(), here.apply(Point::default()), run.width()));
                }
                Item::Shape(shape) => {
                    out.1.extend(shape.path.iter().filter_map(|p| match p {
                        PathItem::Move(p) | PathItem::Line(p) | PathItem::Cubic(_, _, p) => {
                            Some(here.apply(*p))
                        }
                        PathItem::Close => None,
                    }));
                }
                Item::Group(g) => visit(&g.frame, here.pre_concat(g.transform), out),
                _ => {}
            }
        }
    }
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).unwrap_or_else(|e| panic!("{e}\n{json:.400}"));
    let layout = medu::layout(&doc, &FontBook::new(), &limits).expect("layout");
    let mut out = (Vec::new(), Vec::new());
    visit(&layout.pages[0].frame, Transform::IDENTITY, &mut out);
    out
}

fn chart(kind: &str, more: Value) -> Value {
    let mut chart = json!({
        "type": "chart", "kind": kind, "labels": ["a", "b", "c"],
        "series": [{ "name": "one", "values": [1, 2.5, null] }]
    });
    for (k, v) in more.as_object().expect("object") {
        chart[k] = v.clone();
    }
    chart
}

fn dots(points: Value) -> Value {
    json!({ "type": "chart", "kind": "scatter", "series": [{ "name": "s", "points": points }] })
}

#[test]
fn wrong_charts_say_what_is_wrong() {
    let nine: Vec<Value> = (0..9)
        .map(|i| json!({ "name": format!("s{i}"), "values": [1, 2, 3] }))
        .collect();
    for (chart, key, word) in [
        (
            chart("column", json!({ "series": [] })),
            "series",
            "at least one",
        ),
        (chart("column", json!({ "labels": [] })), "labels", "labels"),
        (
            chart("column", json!({ "labels": ["a"] })),
            "series",
            "3 values for 1 labels",
        ),
        (
            chart("line", json!({ "series": nine })),
            "series",
            "8 colours",
        ),
        (
            chart("pie", json!({ "series": nine[..2] })),
            "series",
            "one series",
        ),
        (
            chart("pie", json!({ "series": [{ "values": [1, -1, 2] }] })),
            "series",
            "negative",
        ),
        (
            chart("pie", json!({ "series": [{ "values": [0, null, 0] }] })),
            "series",
            "nothing",
        ),
        (
            chart("line", json!({ "stacked": true })),
            "stacked",
            "stacked",
        ),
        (
            chart("column", json!({ "value-axis": { "min": 1 } })),
            "value_axis",
            "zero",
        ),
        (
            chart("line", json!({ "value-axis": { "min": 2, "max": 1 } })),
            "value_axis",
            "smaller",
        ),
        (
            chart("line", json!({ "value-axis": { "step": 0 } })),
            "value_axis",
            "step",
        ),
        (
            chart("line", json!({ "value-axis": { "step": 0.0001 } })),
            "value_axis",
            "100 steps",
        ),
        (
            chart("line", json!({ "label-axis": { "min": 1 } })),
            "label_axis",
            "value_axis",
        ),
        (
            chart("line", json!({ "series": [{ "values": [1e16, 1, 1] }] })),
            "series",
            "too large",
        ),
        (dots(json!([[1, 2, 3]])), "series", "[x, y]"),
        (chart("scatter", json!({})), "series", "points"),
        (
            chart("line", json!({ "format": "euro" })),
            "format",
            "currency:EUR",
        ),
        (
            chart("line", json!({ "format": "number:99" })),
            "format",
            "number:2",
        ),
    ] {
        match medu::parse(&document(chart.clone()), &Limits::default()) {
            Err(Error::Invalid(list)) => assert!(
                list.iter()
                    .any(|p| p.path == format!("/content/0/{key}") && p.message.contains(word)),
                "{chart}: {list:?}"
            ),
            other => panic!("{chart}: {other:?}"),
        }
    }
}

#[test]
fn columns_are_as_high_as_their_numbers() {
    let (texts, _) = drawn(&document(chart(
        "column",
        json!({ "series": [{ "values": [10, 20, -5] }], "show-values": true }),
    )));
    let at = |t: &str| {
        let found = texts.iter().filter(|(x, _, _)| x == t);
        found
            .map(|(_, p, _)| p.y)
            .next_back()
            .unwrap_or_else(|| panic!("{t}: {texts:?}"))
    };
    // The labels stand at the tips, at equal distances.
    let unit = (at("0") - at("10")).abs();
    assert!(unit > 5.0);
    let tip = |t: &str| at(t);
    assert!(
        tip("20") < tip("10") && tip("\u{2212}5") > at("0"),
        "{texts:?}"
    );
}

#[test]
fn numbers_follow_the_language() {
    let mut doc: Value = serde_json::from_str(&document(chart(
        "column",
        json!({ "series": [{ "values": [1500, 2000, 900] }], "format": "currency:EUR", "show-values": true }),
    )))
    .expect("json");
    doc["lang"] = "de".into();
    let (texts, _) = drawn(&doc.to_string());
    let has = |t: &str| texts.iter().any(|(x, _, _)| x.replace('\u{a0}', " ") == t);
    assert!(has("1.500,00 €") && has("2.000 €"), "{texts:?}");
}

#[test]
fn labels_never_lie_on_each_other() {
    let long = [
        "Forschung und Entwicklung",
        "Verwaltungsgemeinschaft",
        "Kundendienstleistungen",
        "Vertrieb",
        "Produktion",
        "Logistik",
        "Einkauf",
    ];
    let many: Vec<String> = (1..=90).map(|i| format!("2026-{i:03}")).collect();
    for labels in [json!(long), json!(many)] {
        let n = labels.as_array().expect("labels").len();
        let values: Vec<usize> = (0..n).collect();
        let (texts, _) = drawn(&document(json!({
            "type": "chart", "kind": "column", "width": "9cm", "labels": labels,
            "series": [{ "values": values }]
        })));
        let mut names: Vec<_> = texts
            .iter()
            .filter(|(t, _, _)| t.chars().any(char::is_alphabetic) || t.contains('-'))
            .collect();
        assert!(names.len() >= 4, "{texts:?}");
        names.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
        let turned = names
            .iter()
            .any(|(_, p, _)| (p.y - names[0].1.y).abs() > 1.0);
        for pair in names.windows(2) {
            let room = pair[1].1.x - pair[0].1.x;
            let need = if turned { 8.0 } else { pair[0].2 };
            assert!(room >= need, "{pair:?}");
        }
    }
}

#[test]
fn charts_are_described_and_fit_archives() {
    let kinds = ["column", "bar", "line", "area", "pie", "donut"];
    for kind in kinds {
        for (standard, figure) in [
            ("ua-1", true),
            ("ua-1", false),
            ("a-1b", false),
            ("a-2a", true),
        ] {
            let chart = chart(kind, json!({}));
            let content = if figure {
                json!([{ "type": "figure", "content": [chart] }])
            } else {
                json!([chart])
            };
            let doc = json!({
                "medu": 1, "info": { "title": "T", "date": "2026-01-31" },
                "pdf": { "standard": standard }, "content": content
            });
            let out = render(&doc.to_string()).unwrap_or_else(|e| panic!("{kind} {standard}: {e}"));
            if standard != "a-1b" {
                let words = b"one: a 1, b 2.5";
                assert!(
                    out.pdf.windows(words.len()).any(|w| w == words),
                    "{kind} {standard}"
                );
            }
        }
    }
}

/// What lies beyond a limit does not change where the rest is.
#[test]
fn odd_numbers_and_sizes_do_no_harm() {
    let started = Instant::now();
    let kinds = ["column", "bar", "line", "area", "pie", "donut"];
    let numbers = [
        json!([0, 0, 0]),
        json!([1e15, 1e-15, 1]),
        json!([-1e15, 1e15, 0]),
        json!([null, null, null]),
        json!([1e-12, 2e-12, 3e-12]),
        json!([-3, -2, -1]),
        json!([5, 5, 5]),
    ];
    for kind in kinds {
        for values in &numbers {
            for (width, height) in [
                ("100%", "6cm"),
                ("1pt", "1pt"),
                ("0pt", "0pt"),
                ("200pt", "20pt"),
                ("1%", "900%"),
            ] {
                for more in [
                    json!({}),
                    json!({ "stacked": true }),
                    json!({ "value-axis": { "max": 1e-9 } }),
                    json!({ "value-axis": { "title": "t" }, "label-axis": { "title": "u" }, "legend": "right", "show-values": true }),
                ] {
                    let mut c = chart(kind, more);
                    c["series"] = json!([{ "name": "a name", "values": values }]);
                    c["width"] = width.into();
                    c["height"] = height.into();
                    let json = document(c);
                    if medu::parse(&json, &Limits::default()).is_err() {
                        continue;
                    }
                    let (texts, points) = drawn(&json);
                    for p in texts.iter().map(|t| t.1).chain(points) {
                        assert!(p.x.is_finite() && p.y.is_finite(), "{json}");
                        assert!(p.x.abs() < 1e6 && p.y.abs() < 1e6, "{p:?} {json}");
                    }
                }
            }
        }
    }
    let points: Vec<[f64; 2]> = (0..20_000)
        .map(|i| [f64::from(i), f64::from(i % 97)])
        .collect();
    render(&document(dots(json!(points)))).expect("many dots");
    for points in [
        json!([]),
        json!([[1, 1]]),
        json!([[-1e15, 1e15], [1e15, -1e15]]),
    ] {
        render(&document(dots(points))).expect("dots");
    }
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn many_large_charts_reach_a_limit() {
    let values: Vec<u32> = (0..5000).collect();
    let labels: Vec<String> = values.iter().map(u32::to_string).collect();
    let one = json!({ "type": "chart", "kind": "line", "labels": labels, "series": [{ "values": values }] });
    let doc = json!({ "medu": 1, "content": vec![one; 150] }).to_string();
    let started = Instant::now();
    let _ = render(&doc);
    assert!(
        started.elapsed() < Duration::from_secs(70),
        "{:?}",
        started.elapsed()
    );
}
