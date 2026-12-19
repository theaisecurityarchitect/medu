//! The check of the tasks for models tells right answers from wrong ones.

#[allow(dead_code)]
#[path = "../examples/tasks.rs"]
mod tasks;

use std::path::PathBuf;

#[test]
fn right_answers_are_told_from_wrong_ones() {
    let answers = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../evals/answers"));
    for task in tasks::tasks() {
        let id = task["id"].as_str().unwrap();
        for (kind, is_good) in [("good", true), ("wrong", false)] {
            let name = format!("{id}-{kind}");
            let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&name);
            std::fs::create_dir_all(&folder).unwrap();
            let text = std::fs::read_to_string(answers.join(name.clone() + ".json")).unwrap();
            std::fs::write(folder.join("document.json"), &text).unwrap();
            let data = task["data"].as_str().map(|file| {
                let text = task["give"][file].as_str().unwrap();
                serde_json::from_str::<serde_json::Value>(text).unwrap()
            });
            let limits = medu::Limits::default();
            let fonts = medu::FontBook::new();
            let made = medu::render_pdf_with_data(&text, data.as_ref(), &fonts, &limits).unwrap();
            std::fs::write(folder.join("result.pdf"), made.pdf).unwrap();
            let faults = tasks::check(&task, &folder);
            assert_eq!(faults.is_empty(), is_good, "{name}: {faults:?}");
            assert!(faults.len() <= 2, "{name}: {faults:?}");
        }
    }
    // The broken file says what helps.
    let all = tasks::tasks();
    let broken = all.iter().find(|t| t["id"] == "mend").unwrap();
    let broken = broken["give"]["given.json"].as_str().unwrap();
    let told = medu::parse(broken, &medu::Limits::default()).unwrap_err();
    let told = told.to_string();
    assert!(told.contains("navy") && told.contains("table"), "{told}");
}
