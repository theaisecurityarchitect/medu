//! The check of the tasks for models tells right answers from wrong ones.

#[allow(dead_code)]
#[path = "../examples/tasks.rs"]
mod tasks;

use std::path::PathBuf;

use serde_json::Value;

/// What the check says about a document, which is made into a PDF first.
fn faults(task: &Value, name: &str, text: &str) -> Vec<String> {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("document.json"), text).unwrap();
    let data = task["data"].as_str().map(|file| {
        let text = task["give"][file].as_str().unwrap();
        serde_json::from_str::<Value>(text).unwrap()
    });
    let limits = medu::Limits::default();
    let fonts = medu::FontBook::new();
    let made = medu::render_pdf_with_data(text, data.as_ref(), &fonts, &limits);
    let made = made.unwrap_or_else(|e| panic!("{name}: {e}"));
    std::fs::write(folder.join("result.pdf"), made.pdf).unwrap();
    tasks::check(task, &folder)
}

/// Puts other texts in place of some, all at once, so that two can be exchanged.
fn changed(text: &str, change: &serde_json::Map<String, Value>) -> String {
    let mut out = text.to_owned();
    for (i, from) in change.keys().enumerate() {
        assert!(text.contains(from), "{from} is not there");
        out = out.replace(from, &format!("\u{1}{i}\u{2}"));
    }
    for (i, to) in change.values().enumerate() {
        out = out.replace(&format!("\u{1}{i}\u{2}"), to.as_str().unwrap());
    }
    out
}

#[test]
fn right_answers_are_told_from_wrong_ones() {
    let answers = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../evals/answers"));
    let read = |name: &str| std::fs::read_to_string(answers.join(format!("{name}.json"))).unwrap();
    let changes: Value = serde_json::from_str(&read("changes")).unwrap();
    let mut wrong = Vec::new();
    for task in tasks::tasks() {
        let id = task["id"].as_str().unwrap();
        // Right answers that are written in different ways.
        let names = ["good", "good2", "good3"].map(|n| format!("{id}-{n}"));
        let is_there = |name: &String| answers.join(format!("{name}.json")).exists();
        assert!(names[..2].iter().all(is_there), "{id}");
        for name in names.into_iter().filter(is_there) {
            let found = faults(&task, &name, &read(&name));
            if !found.is_empty() {
                wrong.push(format!("{name}: {found:?}"));
            }
        }
        let name = format!("{id}-wrong");
        if faults(&task, &name, &read(&name)).is_empty() {
            wrong.push(format!("{name} was let through"));
        }
        let good: Value = serde_json::from_str(&read(&format!("{id}-good"))).unwrap();
        let all = changes[id].as_array().unwrap();
        assert!(all.len() >= 3, "{id}");
        for change in all {
            let what = change[0].as_str().unwrap();
            let text = changed(&good.to_string(), change[1].as_object().unwrap());
            let found = faults(&task, &format!("{id}-changed"), &text);
            println!("{id}, {what}: {found:?}");
            if found.is_empty() {
                wrong.push(format!("{id}, {what}: was let through"));
            }
        }
        // Other ways to say the same.
        for change in changes["right"][id].as_array().into_iter().flatten() {
            let what = change[0].as_str().unwrap();
            let text = changed(&good.to_string(), change[1].as_object().unwrap());
            let found = faults(&task, &format!("{id}-said"), &text);
            if !found.is_empty() {
                wrong.push(format!("{id}, {what}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The broken file says what helps.
    let all = tasks::tasks();
    let broken = all.iter().find(|t| t["id"] == "mend").unwrap();
    let broken = broken["give"]["given.json"].as_str().unwrap();
    let told = medu::parse(broken, &medu::Limits::default()).unwrap_err();
    let told = told.to_string();
    assert!(told.contains("navy") && told.contains("table"), "{told}");
}
