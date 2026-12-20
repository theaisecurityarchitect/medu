//! What a document or its data can do to the filling: run long, hoard
//! memory, lose values, or bring in what data may not bring in. Most of it was
//! found by the reviews of Kheru and Hieratic, which fill with the same words.

use std::time::{Duration, Instant};

use medu_template::{Limits, Problem, expand};
use serde_json::{Map, Value, json};

/// Fills a document, and sees that it does not take long.
fn quick(doc: &Value) -> Result<Value, Vec<Problem>> {
    let started = Instant::now();
    let out = expand(doc, None, &Limits::default());
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "filling took {took:?}");
    out
}

fn stopped_by(doc: &Value, word: &str) {
    let problems = quick(doc).expect_err("a limit should have been reached");
    assert!(problems[0].message.contains(word), "{problems:?}");
    assert!(problems.len() <= 2, "{problems:?}");
}

fn numbers(n: u32) -> Vec<u32> {
    (0..n).collect()
}

fn many(name: &str, n: usize) -> String {
    vec![name; n].join("+")
}

#[test]
fn rounds_that_give_nothing_cost() {
    stopped_by(
        &json!({ "data": { "l": numbers(400) }, "content": [
            { "type": "each", "in": "l", "content": [
                { "type": "each", "in": "l", "content": [
                    { "type": "each", "in": "l", "content": [] }] }] }] }),
        "too much calculation",
    );
}

#[test]
fn components_cost() {
    let mut components = Map::new();
    for i in 0..7 {
        let uses = vec![json!({ "type": "use", "component": format!("c{}", i + 1) }); 1000];
        components.insert(format!("c{i}"), json!({ "content": uses }));
    }
    components.insert("c7".into(), json!({ "content": [] }));
    stopped_by(
        &json!({ "components": components, "content": [{ "type": "use", "component": "c0" }] }),
        "too much calculation",
    );
}

#[test]
fn text_cannot_be_hoarded() {
    let problems = quick(&json!({ "data": { "s": "x" },
        "let": { "a": many("s", 400), "b": many("a", 400), "c": many("b", 400) },
        "content": ["{{ count(c) }}"] }))
    .expect_err("too long");
    assert!(problems[0].message.contains("1 MB"), "{problems:?}");
}

#[test]
fn names_count_as_text() {
    let mut entry = Map::new();
    entry.insert("k".repeat(100_000), json!(1));
    stopped_by(
        &json!({ "data": { "l": numbers(3000) }, "content": [
            { "type": "each", "in": "l", "content": [entry] }] }),
        "bytes of text",
    );
}

#[test]
fn looking_at_a_parameter_does_not_copy_it() {
    let filled = quick(&json!({ "data": { "big": numbers(20_000) },
        "components": { "c": { "params": { "rows": [] }, "content": [
            { "type": "each", "in": "rows", "as": "r", "content": [
                { "type": "if", "test": "r >= count(rows) - 1", "content": ["{{r}}"] }] }] } },
        "content": [{ "type": "use", "component": "c", "with": { "rows": "{{big}}" } }] }))
    .expect("is within the limits");
    assert_eq!(
        filled["content"],
        json!(["19999"]).as_array().map(|_| json!([19999])).unwrap()
    );
}

#[test]
fn long_chains_need_no_deep_stack() {
    let run = || {
        let doc = json!({ "data": { "a": 1 }, "content": [format!("{{{{{}}}}}", many("a", 498))] });
        expand(&doc, None, &Limits::default()).expect("fills")["content"][0].clone()
    };
    // Deep inside a document as well, on the smallest usual stack.
    let small = std::thread::Builder::new().stack_size(512 << 10).spawn(run);
    assert_eq!(small.expect("starts").join().expect("has room"), json!(498));
}

#[test]
fn a_missing_value_that_is_allowed_costs_no_search() {
    let mut data: Map<String, Value> = (0..50_000)
        .map(|i| (format!("name{i}"), json!(i)))
        .collect();
    data.insert("l".into(), json!(numbers(10_000)));
    let filled = quick(&json!({ "data": data, "content": [
        { "type": "each", "in": "l", "content": [
            { "type": "if", "test": "nope or nothing", "content": ["no"] }] },
        { "type": "each", "in": "l", "content": ["{{ nope | default:'' }}"] }] }))
    .expect("missing values are no problem here");
    assert_eq!(filled["content"].as_array().map(Vec::len), Some(10_000));
}

#[test]
fn numbers_do_not_vanish() {
    let filled = quick(&json!({ "data": { "big": 1e30, "tiny": 1e-45, "id": u64::MAX, "pi": 0.123456789012345 },
        "content": ["{{big}}", "{{tiny}}", "{{id}}", "{{pi}}", "x{{big}} {{tiny}} {{id}}", "{{ tiny + 1 }}"] }))
    .expect("fills");
    assert_eq!(
        filled["content"],
        json!([
            1e30,
            1e-45,
            u64::MAX,
            0.123456789012345,
            "x1e+30 0 18446744073709551615",
            1
        ])
    );
    let problems = quick(&json!({ "data": { "big": 1e30 }, "content": ["{{ big + 1 }}"] }))
        .expect_err("too large to calculate with");
    assert!(problems[0].message.contains("too large"), "{problems:?}");
}

#[test]
fn positions_in_lists_of_lists() {
    let filled = quick(&json!({ "data": { "m": [[1, 2], [3, [4, 5]]] },
        "content": ["{{m.1.0}}", "{{m.0.1}}", "{{ m.1.1.0 + 0.5 }}", "{{ m.*.0 | default:0 }}"] }))
    .expect("fills");
    assert_eq!(filled["content"], json!([3, 2, 4.5, [1, 3]]));
}

#[test]
fn data_brings_no_elements() {
    let picture = json!({ "type": "image", "src": "secret.png" });
    for at in ["{{x}}", "{{list}}"] {
        let problems = quick(
            &json!({ "data": { "x": picture, "list": [[picture]], "s": "{{secret}}" },
            "content": [at] }),
        )
        .expect_err("refused");
        assert!(problems[0].message.contains("element"), "{problems:?}");
    }
    let filled = quick(
        &json!({ "data": { "s": "{{secret}}", "secret": 1 }, "content": ["{{s}}", "a {{s}}"] }),
    );
    assert_eq!(
        filled.expect("fills")["content"],
        json!(["{{secret}}", "a {{secret}}"])
    );
}
