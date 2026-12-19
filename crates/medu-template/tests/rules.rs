//! What programs for different kinds of documents need: rules for what may
//! stand where, texts outside the document, and the language.

use medu_template::format::{Date, Decimal, Locale};
use medu_template::{
    Filler, Limits, Place, Problem, Rules, expand, expand_by, expand_with, is_name, locale_of,
};
use serde_json::{Map, Value, json};

fn fill(doc: Value) -> Result<Value, Vec<Problem>> {
    expand(&doc, None, &Limits::default())
}

fn fails(doc: Value) -> Problem {
    fill(doc).expect_err("should be refused").remove(0)
}

/// In a presentation a slide and a chart are objects without a `type`.
#[test]
fn objects_can_be_refused_altogether() {
    let by = |doc: Value| {
        let objects = |at: &Place| at.key == "with" && at.path[0] == "changes";
        let rules = Rules {
            objects: Some(&objects),
            ..Rules::default()
        };
        expand_by(&doc, None, &Limits::default(), rules).map(|(filled, _)| filled)
    };
    let data = json!({ "x": { "src": "secret.png" }, "list": [[{ "a": 1 }]], "n": [[1, "a"]] });
    for at in [json!("{{x}}"), json!(["{{list}}"]), json!([["{{x}}"]])] {
        let problems = by(json!({ "data": data, "slides": at })).expect_err("refused");
        assert!(problems[0].message.contains("an object"), "{problems:?}");
    }
    let each = json!({ "type": "each", "in": "list.0", "content": ["{{item}}"] });
    assert!(by(json!({ "data": data, "slides": [each] })).is_err());
    // Lists of values pass, and so do objects where they are asked for.
    let filled = by(json!({ "data": data, "rows": "{{n}}", "changes": [{ "with": "{{x}}" }] }));
    assert_eq!(
        filled.expect("fills"),
        json!({ "rows": [[1, "a"]], "changes": [{ "with": { "src": "secret.png" } }] })
    );
    // A component takes an object and can use its parts, not put it in. What
    // the author writes goes in as it is.
    let component = |content: &str, who: Value| {
        by(json!({ "data": data,
            "components": { "c": { "params": { "who": null }, "content": [content] } },
            "slides": [{ "type": "use", "component": "c", "with": { "who": who } }] }))
    };
    let filled = component("{{who.src}}", json!("{{x}}")).expect("a part");
    assert_eq!(filled["slides"], json!(["secret.png"]));
    assert!(component("{{who}}", json!("{{x}}")).is_err());
    let filled = component("{{who}}", json!({ "title": "{{x.src}}" })).expect("the author's");
    assert_eq!(filled["slides"], json!([{ "title": "secret.png" }]));
}

#[test]
fn some_texts_are_taken_as_they_are() {
    let raw = |at: &Place| at.key == "source" && at.kind == Some("diagram");
    let rules = Rules {
        raw: Some(&raw),
        ..Rules::default()
    };
    let source = "A{{Prepare}} --> B";
    let doc = json!({ "data": { "d": source }, "content": [
        { "source": source, "type": "diagram" }, { "source": "{{d}}", "type": "diagram" },
        { "type": "other", "list": [{ "type": "diagram", "source": source }], "source": "{{d}}!" }] });
    let (filled, _) = expand_by(&doc, None, &Limits::default(), rules).expect("fills");
    assert_eq!(filled["content"][0]["source"], source);
    assert_eq!(filled["content"][1]["source"], source);
    assert_eq!(filled["content"][2]["list"][0]["source"], source);
    assert_eq!(filled["content"][2]["source"], format!("{source}!"));
}

#[test]
fn a_guard_knows_the_place() {
    let seen = std::cell::RefCell::new(Vec::new());
    let doc = json!({ "data": { "s": "x", "l": ["y"] }, "content": [
        { "type": "equation", "tex": "a{{s}}" }, { "tex": ["{{l}}"] }] });
    expand_with(&doc, None, &Limits::default(), &|at| {
        seen.borrow_mut()
            .push((at.path.join("/"), at.kind.map(str::to_owned), at.whole));
        Ok(at.text.into())
    })
    .expect("fills");
    assert_eq!(
        seen.into_inner(),
        [
            (
                "content/0/tex".to_owned(),
                Some("equation".to_owned()),
                false
            ),
            ("content/1/tex/0".to_owned(), None, true),
        ]
    );
}

#[test]
fn texts_outside_the_document_use_the_same_values() {
    let doc = json!({ "lang": "de", "data": { "n": 1234.5, "l": [1, 2] }, "let": { "d": "n * 2" },
        "content": ["{{d}}"] });
    let (_, mut filler) = expand_by(&doc, None, &Limits::default(), Rules::default()).expect("ok");
    assert_eq!(filler.values()["d"], 2469);
    assert_eq!(filler.sentence("{{d}}", "/a", &[]), Ok("2469".into()));
    let x = json!("{{n}}");
    let own: [(&str, &Value); 1] = [("x", &x)];
    assert_eq!(
        filler.sentence("{{n | number:2}} {{x}}", "/a", &own),
        Ok("1.234,50 {{n}}".into())
    );
    assert_eq!(filler.sentence("{{x}}", "/a", &own), Ok("{{n}}".into()));
    let problems = filler
        .sentence("{{l}}", "/a/b", &[])
        .expect_err("a list is no text");
    assert_eq!(problems[0].path, "/a/b");
    assert_eq!(filler.test("count(l) == 2 and n > 5", "/t", &[]), Ok(true));
    assert_eq!(filler.test("nope", "/t", &[]), Ok(false));
    assert!(
        filler.test("l +", "/t", &[]).is_err() && filler.test("n | number", "/t", &[]).is_err()
    );
    assert_eq!(filler.locale(), Locale::of("de", None));
}

/// The document and the texts beside it share one budget.
#[test]
fn what_the_document_cost_counts_for_the_rest() {
    let limits = Limits {
        max_bytes: 29,
        ..Limits::default()
    };
    let doc = json!({ "data": { "s": "0123456789" }, "content": "{{s}}{{s}}" });
    let (_, mut filler) = expand_by(&doc, None, &limits, Rules::default()).expect("fits");
    let problems = filler.sentence("{{s}}", "/a", &[]).expect_err("too much");
    assert!(problems[0].message.contains("29 bytes"), "{problems:?}");
}

#[test]
fn calculated_values_do_not_fill_the_memory() {
    let list: Vec<u32> = (0..50_000).collect();
    let lets: Map<String, Value> = (0..100).map(|i| (format!("c{i}"), json!("list"))).collect();
    let problem =
        fails(json!({ "data": { "list": list }, "let": lets, "content": ["{{count(c9)}}"] }));
    assert!(
        problem.message.contains("more than a document may"),
        "{problem:?}"
    );
    // Within a loop they are let go after each round.
    let lets = json!({ "a": "list.* ", "b": "a", "c": "b" });
    let rounds: Vec<u32> = (0..60).collect();
    let filled = fill(
        json!({ "data": { "list": list, "rounds": rounds }, "content": [
        { "type": "each", "in": "rounds", "let": lets, "content": ["{{count(c)}}"] }] }),
    );
    assert_eq!(filled.expect("fits")["content"][59], 50_000);
}

#[test]
fn problems_end_the_work() {
    let many: Vec<u32> = (0..100_000).collect();
    let problems = fill(json!({ "data": { "l": many }, "content": [
        { "type": "each", "in": "l", "content": ["{{nope}}"] }] }))
    .expect_err("missing");
    assert_eq!(problems.len(), 100);
}

#[test]
fn the_language_may_come_from_the_data() {
    let filled = |lang: &str| {
        fill(
            json!({ "lang": lang, "data": { "l": "de", "n": 1, "nested": "{{l}}" },
            "x": "{{ 1234.5 | number:1 }}" }),
        )
    };
    let out = filled("{{ l }}").expect("known");
    assert_eq!((&out["lang"], &out["x"]), (&json!("de"), &json!("1.234,5")));
    assert_eq!(filled("de-Latn-CH").expect("known")["x"], "1’234.5");
    for lang in ["{{ l + 'x' }}", "{{missing}}", "{{n}}", "{{l}}-CH"] {
        assert_eq!(filled(lang).expect_err(lang)[0].path, "/lang", "{lang}");
    }
    assert_eq!(locale_of("de-DE", Some("CH")), Locale::of("de", Some("CH")));
}

#[test]
fn formats_say_what_they_do_not_know() {
    for source in [
        "{{d | date:nope}}",
        "{{d | date:long:short}}",
        "{{d | upper:1}}",
        "{{t | date}}",
        "{{n | number:2:3}}",
        "{{n | currency:'a b'}}",
    ] {
        let data = json!({ "d": "2026-12-18", "t": "2026-12-18T99:99", "n": 1 });
        fails(json!({ "data": data, "content": [source] }));
    }
    let filled = fill(json!({ "data": { "d": "2026-12-18T09:30:00+0100", "n": 1 },
        "content": ["{{d | date:'D MMMM'}}", "{{n | currency:sek}}", "{{n | currency:'Fr.'}}"] }));
    assert_eq!(
        filled.expect("fills")["content"],
        json!(["18 December", "SEK\u{a0}1.00", "Fr.\u{a0}1.00"])
    );
    assert!(Date::parse("2026-12-18 09:30").is_some() && Date::parse("2026-12-18x").is_none());
}

#[test]
fn large_numbers_are_divided() {
    let n = |s: &str| Decimal::parse(s).expect("a number");
    let over = |a: &str, b: &str| n(a).over(n(b)).map(|d| d.to_string());
    assert_eq!(
        over("100000000000000000000", "3").as_deref(),
        Ok("33333333333333333333.333333333333")
    );
    assert_eq!(over("-2", "3").as_deref(), Ok("-0.666666666667"));
    assert_eq!(over("0.000000000001", "8000000").as_deref(), Ok("0"));
    assert_eq!(over("7", "0.5").as_deref(), Ok("14"));
    assert!(over("1", "0").is_err());
}

#[test]
fn rounded_numbers_calculate() {
    let filled = fill(
        json!({ "data": { "a": 0.123_456_789_012_345_6, "l": [0.1, 1e-40] },
        "content": ["{{ a + 1 }}", "{{ a > 0.1 }}", "{{ sum(l) }}", "{{ a == a }}", "{{ a | number:2 }}", "{{ max(a, 0) }}"] }),
    );
    assert_eq!(
        filled.expect("fills")["content"],
        json!([
            1.123_456_789_012,
            true,
            0.1,
            true,
            "0.12",
            0.123_456_789_012
        ])
    );
    assert!(is_name("größe_2") && !is_name("2x") && !is_name("a-b") && !is_name(""));
    assert!(Filler::new(&json!([]), None, &Limits::default()).is_err());
}

#[test]
fn the_guard_sees_every_value_where_it_is_asked() {
    let doc = json!({ "data": { "v": 12, "t": "ab" }, "components": { "c": { "params": { "p": null },
        "content": [{ "equation": "y^{{p}}" }] } },
        "content": [{ "equation": "x^{{v}} {{t}} {{v | number:1}} {{v}}", "title": "{{v}}!" },
            { "type": "use", "component": "c", "with": { "p": "no {{v}}" } }] });
    let seen = std::cell::RefCell::new(Vec::new());
    let rules = Rules {
        guard: Some(&|at| {
            seen.borrow_mut().push((at.text.to_owned(), at.own));
            Ok(format!("[{}]", at.text).into())
        }),
        every: Some(&|at| at.key == "equation"),
        ..Rules::default()
    };
    let filled = expand_by(&doc, None, &Limits::default(), rules).expect("fills");
    assert_eq!(
        filled.0["content"],
        json!([{ "equation": "x^[12] [ab] [12.0] [12]", "title": "12!" }, { "equation": "y^[no 12]" }])
    );
    let own: Vec<bool> = seen.borrow().iter().map(|s| s.1).collect();
    assert_eq!(own, [true, false, false, true, true]);
}

/// Data stays known as data on every way into a component.
#[test]
fn what_was_mixed_is_known_wherever_it_ends() {
    let seen = |with: serde_json::Value, used: &str| {
        let found = std::cell::RefCell::new(Vec::new());
        let doc = json!({ "data": { "a": "DATA", "l": ["DATA"] },
            "components": {
                "c": { "params": { "f": null }, "content": [{ "equation": used }] },
                "d": { "params": { "h": null }, "content": [
                    { "type": "use", "component": "c", "with": { "f": "{{h}}" } }] } },
            "content": [{ "type": "use", "component": if with.get("h").is_some() { "d" } else { "c" },
                "with": with }] });
        let rules = Rules {
            guard: Some(&|at| {
                if at.key == "equation" {
                    found.borrow_mut().push((at.own, at.mixed));
                }
                Ok(at.text.into())
            }),
            ..Rules::default()
        };
        expand_by(&doc, None, &Limits::default(), rules).expect("fills");
        found.into_inner()
    };
    let (mixed, data) = (vec![(false, true)], vec![(false, false)]);
    for (with, used, expected) in [
        (json!({ "f": "y {{a}}" }), "{{f}}", &mixed),
        (json!({ "f": "y {{a}}" }), "{{f}} + 1", &mixed),
        (json!({ "f": "y {{a | lower}}" }), "{{f | upper}}", &mixed),
        (json!({ "f": { "g": "y {{a}}" } }), "{{f.g}}", &mixed),
        (
            json!({ "f": { "g": "y {{a}}" } }),
            "{{f.g | default:a}}",
            &mixed,
        ),
        (
            json!({ "f": { "g": { "h": "y {{a}}" } } }),
            "{{f.g.h}}!",
            &mixed,
        ),
        (json!({ "f": ["x", "y {{a}}"] }), "{{f.1}}", &mixed),
        (
            json!({ "f": { "g": ["x", { "h": "y {{a}}" }] } }),
            "{{f.g.1.h}}",
            &mixed,
        ),
        (
            json!({ "f": { "g": { "type": "each", "in": "l", "content": [{ "h": "y {{item}}" }] } } }),
            "{{f.g.0.h}}",
            &mixed,
        ),
        (json!({ "h": "y {{a}}" }), "{{f}}", &mixed),
        (json!({ "h": { "g": "y {{a}}" } }), "{{f.g}}", &mixed),
        // Data alone, beside something that was mixed.
        (
            json!({ "f": { "g": "y {{a}}", "h": "{{a}}" } }),
            "{{f.h}}",
            &data,
        ),
        (json!({ "f": "{{a}}" }), "{{f}}", &data),
        // Words of the document alone.
        (
            json!({ "f": { "g": "y {{a}}", "h": "x" } }),
            "{{f.h}}",
            &vec![],
        ),
    ] {
        assert_eq!(seen(with.clone(), used), *expected, "{with} {used}");
    }
}

/// Texts that an expression joins are as mixed as those in one text, and what
/// the document says itself stays known beside them.
#[test]
fn what_an_expression_joins_is_mixed() {
    let seen = |content: serde_json::Value| {
        let found = std::cell::RefCell::new(Vec::new());
        let doc = json!({
            "data": { "a": "DATA", "n": 3, "l": ["DATA", "DATA"], "nums": [1, 2] },
            "let": { "w": "'y + ' + a", "again": "w", "len": "count('y' + a)", "sum": "n + 1" },
            "components": {
                "c": { "params": { "f": null }, "content": [{ "equation": "{{f}}" }] },
                "more": { "params": { "f": null }, "content": [{ "equation": "{{ 'y + ' + f }}" }] },
                "rows": { "params": { "rows": null }, "content": [
                    { "type": "each", "in": "rows", "as": "r", "content": [{ "equation": "{{r.f}}" }] }] },
                "on": { "params": { "rows": null }, "content": [
                    { "type": "use", "component": "rows", "with": { "rows": "{{rows}}" } }] } },
            "content": content });
        let rules = Rules {
            guard: Some(&|at| {
                if at.key == "equation" {
                    found.borrow_mut().push(at.mixed);
                }
                Ok(at.text.into())
            }),
            ..Rules::default()
        };
        expand_by(&doc, None, &Limits::default(), rules).expect("fills");
        found.into_inner()
    };
    let equation = |text: &str| seen(json!([{ "equation": text }]));
    let hand = |name: &str, with: serde_json::Value| {
        seen(json!([{ "type": "use", "component": name, "with": with }]))
    };
    for text in [
        "{{ 'y + ' + a }}",
        "{{ a + ' + y' }}",
        "{{ a + a }}",
        "{{ join(l, ' + ') }}",
        "{{ join(l) | upper }}",
        "{{ join(nums, a) }}",
        "{{w}}",
        "{{again}}",
        "x {{w}}",
    ] {
        assert_eq!(equation(text), [true], "{text}");
    }
    for text in [
        "{{a}}",
        "{{ join(nums, ' + ') }}",
        "{{ a | upper }}",
        "{{ n | number:2 }}",
    ] {
        assert_eq!(equation(text), [false], "{text}");
    }
    for nothing in ["{{len}}", "{{sum}}", "{{ 'y + ' + 'x' }}"] {
        assert!(!equation(nothing).contains(&true), "{nothing}");
    }
    let each = json!([{ "type": "each", "in": "l", "let": { "w": "'y + ' + item" },
        "content": [{ "equation": "{{w}}" }] }]);
    assert_eq!(seen(each), [true, true]);
    assert_eq!(hand("c", json!({ "f": "{{ 'y + ' + a }}" })), [true]);
    assert_eq!(hand("more", json!({ "f": "{{a}}" })), [true]);
    // A number has no words.
    assert!(hand("c", json!({ "f": "x = {{ n | number:2 }}" })).is_empty());
    assert!(hand("c", json!({ "f": "x = {{n}}" })).is_empty());
    // Rows know of each other's fields, also when they are handed on.
    let rows = json!([{ "f": "x^2", "c": "for {{a}}" }, { "f": "y {{a}}" }, { "f": "{{a}}" }]);
    for name in ["rows", "on"] {
        assert_eq!(hand(name, json!({ "rows": rows })), [true, false], "{name}");
    }
    let row = json!({ "f": "x^2", "c": "for {{a}}" });
    let many: Vec<_> = std::iter::repeat_n(row, 2000).collect();
    assert!(hand("rows", json!({ "rows": many })).is_empty());
}

/// A command in quotes does not lose its backslash in silence.
#[test]
fn letters_have_no_meaning_after_a_backslash_in_quotes() {
    let fill = |text: &str| filled(json!({ "content": [text] }));
    assert_eq!(fill(r"{{ 'a\\b\'c' }}"), Ok(json!([r"a\b'c"])));
    let err = fill(r"{{ '\alpha' }}").expect_err("a command");
    assert!(err.contains("twice"), "{err}");
}

fn filled(doc: serde_json::Value) -> Result<serde_json::Value, String> {
    let filled = medu_template::expand(&doc, None, &Limits::default());
    filled
        .map(|v| v["content"].clone())
        .map_err(|p| format!("{} {}", p[0].path, p[0].message))
}

/// An entry without a field does not hide the others where a value may be
/// missing; where it may not, it is still an error.
#[test]
fn one_entry_without_a_field_says_nothing_about_the_others() {
    let data = json!({ "p": [{ "mail": "a", "n": 5 }, { "mail": "b" }, {}] });
    let fill = |text: &str| filled(json!({ "data": data, "content": [text] }));
    assert_eq!(
        fill("{{count(p.*.mail)}} of {{count(p)}}"),
        Ok(json!(["2 of 3"]))
    );
    assert_eq!(fill("{{sum(p.*.n) | default:0}}"), Ok(json!([5])));
    assert_eq!(fill("{{count(p.*.male)}}"), Ok(json!([0])));
    assert!(fill("{{sum(p.*.n)}}").is_err());
    let test = json!({ "data": data, "content": [
        { "type": "if", "test": "sum(p.*.n) > 0", "content": ["yes"], "else": ["no"] }] });
    assert_eq!(filled(test), Ok(json!(["yes"])));
}

#[test]
fn formats_take_what_the_data_has() {
    let fill = |text: &str| {
        filled(json!({ "lang": "de", "content": [text], "data": {
            "price": 0.085, "whole": 12, "cur": "USD", "EUR": 1.1, "day": "2026-01-08", "none": null } }))
        .map(|v| v[0].as_str().map(|s| s.replace('\u{a0}', " ")).unwrap_or_default())
    };
    for (text, expected) in [
        ("{{price | currency:EUR:auto}}", "0,085 €"),
        ("{{whole | currency:EUR:auto}}", "12,00 €"),
        ("{{whole | currency:JPY:auto}}", "12 ¥"),
        ("{{whole | currency:cur}}", "12,00 $"),
        ("{{whole | currency:EUR}}", "12,00 €"),
        ("{{day | date:short | default:'open'}}", "08.01.2026"),
        ("{{gone.day | date:short | default:'open'}}", "open"),
        ("{{none | default:'' | date:short}}", ""),
    ] {
        assert_eq!(fill(text).as_deref(), Ok(expected), "{text}");
    }
    assert!(fill("{{none | date:short}}").is_err());
    assert!(fill("{{day | date:DDD}}").is_err());
}

#[test]
fn defaults_of_parameters_may_use_the_data() {
    let doc = |default: &str| {
        json!({
            "components": { "c": { "params": { "x": default }, "content": ["{{x}}"] } },
            "data": { "color": "red" },
            "content": [{ "type": "use", "component": "c" },
                        { "type": "use", "component": "c", "with": { "x": "blue" } }]
        })
    };
    assert_eq!(filled(doc("{{color}}")), Ok(json!(["red", "blue"])));
    let err = filled(doc("{{colour}}")).expect_err("unknown");
    assert!(err.starts_with("/components/c/params/x "), "{err}");
}

#[test]
fn parameters_are_bounded() {
    let params: serde_json::Map<String, serde_json::Value> =
        (0..100_000).map(|i| (format!("p{i}"), json!(1))).collect();
    let started = std::time::Instant::now();
    let err = filled(json!({
        "components": { "c": { "params": params, "content": [] } },
        "content": [{ "type": "use", "component": "c" }]
    }))
    .expect_err("too many");
    assert!(err.contains("at most 200 parameters"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}
