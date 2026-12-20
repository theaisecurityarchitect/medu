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

fn measured(more: Value) -> Value {
    let mut chart = json!({
        "type": "chart", "kind": "histogram",
        "series": [{ "name": "Days", "values": [1.5, 2.5, null, 2.6, 4.0] }]
    });
    for (k, v) in more.as_object().expect("object") {
        chart[k] = v.clone();
    }
    chart
}

#[test]
fn histograms_count_what_was_measured() {
    let more = json!({ "bin_width": 1, "show_values": true, "format": "currency:EUR" });
    let (texts, _) = drawn(&document(measured(more)));
    let all: Vec<&str> = texts.iter().map(|(t, _, _)| t.as_str()).collect();
    for edge in ["€1", "€2", "€3", "€4"] {
        assert_eq!(all.iter().filter(|t| **t == edge).count(), 1, "{all:?}");
    }
    // Once at the axis, and at their columns; nobody counts halves.
    assert_eq!(all.iter().filter(|t| **t == "1").count(), 3, "{all:?}");
    assert_eq!(all.iter().filter(|t| **t == "2").count(), 2, "{all:?}");
    assert!(all.iter().all(|t| !t.contains("0.5")), "{all:?}");
    // Whole numbers stand below their columns.
    let whole = json!({ "series": [{ "values": [3, 4, 4, 6] }] });
    let (texts, _) = drawn(&document(measured(whole)));
    let x = |t: &str| {
        let found = texts.iter().rfind(|(x, _, _)| x == t);
        found.map(|(_, p, w)| p.x + w / 2.0).expect(t)
    };
    let step = x("4") - x("3");
    assert!(step > 50.0 && (x("6") - x("5") - step).abs() < 0.1);
    assert!(texts.iter().all(|(t, _, _)| t != "7"));
}

#[test]
fn histograms_can_show_shares() {
    let more =
        json!({ "bin_width": 1, "show_values": true, "value_axis": { "format": "percent" } });
    let (texts, _) = drawn(&document(measured(more)));
    let texts: Vec<&str> = texts.iter().map(|(t, _, _)| t.as_str()).collect();
    // One, two and one of four.
    assert_eq!(
        texts.iter().filter(|t| **t == "50%").count(),
        2,
        "{texts:?}"
    );
    assert!(
        texts.contains(&"25%") && !texts.contains(&"100%"),
        "{texts:?}"
    );
}

#[test]
fn numbers_at_odd_ends_stay_short() {
    let odd = json!({ "bins": 11, "series": [{ "values": [1, 2, 1.5] }] });
    let chart = measured(odd);
    let (texts, _) = drawn(&document(chart.clone()));
    assert!(texts.iter().all(|(t, _, _)| t.len() <= 6), "{texts:?}");
    let pdf = render(&document(chart)).expect("pdf").pdf;
    // Such a text is written as numbers of two bytes.
    let told = "1\u{2013}1.0909: 1".encode_utf16();
    let told: String = told.map(|n| format!("{n:04X}")).collect();
    assert!(String::from_utf8_lossy(&pdf).contains(&told));
    let tiny = json!({ "series": [{ "values": [1e-12, 2e-12, 7e-12] }] });
    let (texts, _) = drawn(&document(measured(tiny)));
    assert!(
        texts.iter().any(|(t, _, _)| t == "2e\u{2212}12"),
        "{texts:?}"
    );
}

/// A value far away does not press the others flat onto zero, and those that
/// are equal stand side by side.
#[test]
fn values_beyond_are_told_and_do_not_move_the_axis() {
    let far = json!({ "series": [{ "name": "n", "samples": [
        [98, 98.2, 97.6, 98.8, 98.3, 98.1, 98.4, 98.2, 97.9, 98, 150, 150], [99, 99, 99], []] }] });
    let boxes = chart("box-plot", far);
    let (texts, points) = drawn(&document(boxes.clone()));
    assert!(texts.iter().all(|(t, _, _)| t != "0"), "{texts:?}");
    assert!(points.len() > 20);
    let pdf = render(&document(boxes)).expect("pdf").pdf;
    assert!(String::from_utf8_lossy(&pdf).contains("98.8 (150, 150)"));
}

#[test]
fn boxes_show_the_median_and_what_lies_beyond() {
    let more = json!({ "show_values": true, "series": [{ "name": "n", "samples": [
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 40], [5, 6, 7], [null]] }] });
    let boxes = chart("box_plot", more);
    let (texts, points) = drawn(&document(boxes.clone()));
    assert!(texts.iter().any(|(t, _, _)| t == "6.5"), "{texts:?}");
    assert!(points.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    let pdf = render(&document(boxes)).expect("pdf").pdf;
    let pdf = String::from_utf8_lossy(&pdf);
    // The ends and the quarters are told to those who cannot see it.
    assert!(pdf.contains("a 1 / 3.25 / 6.5 / 9.75 / 11"));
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
            measured(json!({ "bins": 2, "bin_width": 1 })),
            "bin_width",
            "not both",
        ),
        (measured(json!({ "bins": 0 })), "bins", "1 to 100"),
        (measured(json!({ "bins": 3.5 })), "bins", "1 to 100"),
        (
            measured(json!({ "value_axis": { "min": -5 } })),
            "value_axis",
            "counts from zero",
        ),
        (measured(json!({ "bins": 101 })), "bins", "1 to 100"),
        (
            measured(json!({ "bin_width": 0 })),
            "bin_width",
            "above zero",
        ),
        (
            measured(json!({ "bin_width": 1e-3 })),
            "bin_width",
            "0.05 wide",
        ),
        (measured(json!({ "labels": ["a"] })), "labels", "no labels"),
        (
            measured(json!({ "series": [{ "values": [null] }] })),
            "series",
            "at least one value",
        ),
        (
            measured(json!({ "series": [{ "values": [1] }, { "values": [1] }] })),
            "series",
            "one series",
        ),
        (
            measured(json!({ "label_axis": { "step": 1 } })),
            "label_axis",
            "follow",
        ),
        (
            measured(json!({ "value_axis": { "min": 1 } })),
            "value_axis",
            "zero",
        ),
        (measured(json!({ "stacked": true })), "stacked", "stacked"),
        (chart("column", json!({ "bins": 3 })), "bins", "histogram"),
        (chart("box-plot", json!({})), "series", "samples"),
        (
            chart("box-plot", json!({ "series": [{ "samples": [[1]] }] })),
            "series",
            "1 lists",
        ),
        (
            chart(
                "box-plot",
                json!({ "series": [{ "samples": [[], [null], []] }] }),
            ),
            "series",
            "at least one value",
        ),
        (
            chart(
                "box-plot",
                json!({ "series": [{ "samples": [[1], [1e16], []] }] }),
            ),
            "series",
            "too large",
        ),
        (
            chart(
                "column",
                json!({ "series": [{ "values": [1, 2, 3], "samples": [[1]] }] }),
            ),
            "series",
            "box-plot",
        ),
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
    let kinds = [
        "column",
        "bar",
        "line",
        "area",
        "pie",
        "donut",
        "histogram",
        "box-plot",
    ];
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
                    if kind == "histogram" {
                        c["labels"] = json!([]);
                    }
                    if kind == "box-plot" {
                        let twice = [values.as_array().unwrap().as_slice(); 2].concat();
                        c["series"] = json!([{ "samples": [twice, values, []] }]);
                    }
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

type Placed = (String, Point, f64);

/// Where two texts of about this size lie on each other.
fn overlaps(texts: &[Placed], size: f64) -> Vec<(&Placed, &Placed)> {
    let mut out = Vec::new();
    for (n, a) in texts.iter().enumerate() {
        for b in &texts[n + 1..] {
            if a.1.x < b.1.x + b.2 - 0.5
                && b.1.x < a.1.x + a.2 - 0.5
                && (a.1.y - b.1.y).abs() < size * 0.6
            {
                out.push((a, b));
            }
        }
    }
    out
}

#[test]
fn nothing_written_lies_on_something_else() {
    let names = |n: usize, t: &str| (0..n).map(|i| format!("{t}{i}")).collect::<Vec<_>>();
    let series = |n: usize, rows: usize, t: &str| -> Value {
        (0..n)
            .map(|s| {
                let v: Vec<i64> = (0..rows).map(|i| (i * 7 + s * 5) as i64 % 19 - 9).collect();
                json!({ "name": format!("{t}{s}"), "values": v })
            })
            .collect()
    };
    for kind in ["column", "bar", "line", "area"] {
        for (rows, count, height, name) in [
            (30, 1, "4cm", "n"),
            (2, 8, "3cm", "A series with quite a long name "),
            (3, 2, "4cm", "s"),
            (40, 2, "5cm", "s"),
        ] {
            for stacked in [false, true] {
                if stacked && matches!(kind, "line" | "area") {
                    continue;
                }
                let mut chart = json!({
                    "type": "chart", "kind": kind, "height": height, "show-values": true,
                    "labels": names(rows, "n"), "series": series(count, rows, name)
                });
                if stacked {
                    chart["stacked"] = json!(true);
                }
                let (texts, _) = drawn(&document(chart));
                let bad = overlaps(&texts, 8.0);
                assert!(bad.is_empty(), "{kind} {rows} {stacked}: {bad:?}");
            }
        }
    }
}

#[test]
fn numbers_at_the_ends_of_bars_stay_in_the_chart() {
    for values in [[-9, 4, 7], [9, 10, 10], [-10, -10, -1]] {
        for kind in ["bar", "column"] {
            let doc = json!({
                "medu": 1, "page": { "width": "12cm", "height": "12cm", "margin": "1cm" },
                "content": [{
                    "type": "chart", "kind": kind, "show-values": true, "height": "4cm",
                    "format": "currency:EUR", "labels": ["a", "b", "c"],
                    "series": [{ "values": values }]
                }]
            });
            let (texts, _) = drawn(&doc.to_string());
            assert!(overlaps(&texts, 8.0).is_empty(), "{kind} {values:?}");
            for (text, at, width) in &texts {
                let (left, right) = (72.0 / 2.54, 11.0 * 72.0 / 2.54);
                assert!(
                    at.x > left - 0.1 && at.x + width < right + 0.1,
                    "{kind} {values:?}: {text} {at:?}"
                );
                assert!(at.y > left && at.y < 5.0 * 72.0 / 2.54 + 0.1, "{text}");
            }
        }
    }
}

#[test]
fn every_tick_says_another_number() {
    for (values, format) in [
        (json!([100.001, 100.002, 100.003]), "number:1"),
        (json!([0.001, 0.002, 0.0025]), "percent"),
        (json!([1.1, 1.2, 1.3]), "currency:JPY"),
        (json!([0.2, 0.4, 0.9]), "number:0"),
    ] {
        let mut c = chart("line", json!({ "format": format }));
        c["series"] = json!([{ "values": values }]);
        let (texts, _) = drawn(&document(c));
        let mut ticks: Vec<_> = texts
            .iter()
            .map(|t| &t.0)
            .filter(|t| t.chars().any(|c| c.is_ascii_digit()))
            .collect();
        let all = ticks.len();
        ticks.sort();
        ticks.dedup();
        assert!(all >= 3 && ticks.len() == all, "{format}: {texts:?}");
    }
}

/// The number of a dot at the foot of a steep line is below it.
#[test]
fn lines_leave_their_numbers_free() {
    let mut c = chart("line", json!({ "show-values": true, "width": "3.5cm" }));
    c["series"] = json!([{ "values": [41, 93, 42] }]);
    c["value-axis"] = json!({ "min": 0 });
    let (texts, _) = drawn(&document(c));
    let y = |t: &str| texts.iter().find(|x| x.0 == t).expect(t).1.y;
    let (zero, hundred) = (y("0"), y("100"));
    let dot = |v: f64| zero + (hundred - zero) * v / 100.0;
    assert!(y("41") > dot(41.0) && y("42") > dot(42.0), "{texts:?}");
    assert!(y("93") < dot(93.0), "{texts:?}");
}

#[test]
fn what_an_axis_cuts_off_is_reported() {
    for (value, warned) in [(2000, true), (100, false)] {
        let mut c = chart("column", json!({ "value-axis": { "max": 100 } }));
        c["series"] = json!([{ "values": [5, value, 1] }]);
        c["labels"] = json!(["two\nlines", "b", "c"]);
        let out = render(&document(c)).expect("chart");
        assert_eq!(
            out.warnings.iter().any(|w| w.contains("cut off")),
            warned,
            "{:?}",
            out.warnings
        );
    }
}
