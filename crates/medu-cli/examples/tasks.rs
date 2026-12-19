//! Development only: prepares the tasks in `evals/tasks.json` for a model that
//! writes documents, and checks what it made. Nothing is sent anywhere, and no
//! model is started here.
//!
//! ```text
//! cargo run --example tasks -- prepare <folder> [task ...]   a folder for each task
//! cargo run --example tasks -- check <folder> [task ...]     looks at <folder>/<task>
//! ```

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

const TASKS: &str = include_str!("../../../evals/tasks.json");
/// The largest file that is looked at, in bytes.
const MOST: u64 = 16 << 20;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(command), Some(folder)) = (args.first(), args.get(1)) else {
        eprintln!("usage: tasks prepare|check <folder> [task ...]");
        return ExitCode::from(2);
    };
    let folder = Path::new(folder);
    let mut is_good = true;
    for task in tasks() {
        let id = task["id"].as_str().unwrap_or_default();
        if args.len() > 2 && !args[2..].iter().any(|a| a == id) {
            continue;
        }
        let done = match command.as_str() {
            "prepare" => prepare(&task, &folder.join(id)),
            "check" => {
                let faults = check(&task, &folder.join(id));
                if faults.is_empty() {
                    println!("{id}: good");
                } else {
                    is_good = false;
                    println!("{id}: {}", faults.join("; "));
                }
                Ok(())
            }
            _ => Err(format!("there is no command {command}")),
        };
        if let Err(e) = done {
            eprintln!("{id}: {e}");
            return ExitCode::from(2);
        }
    }
    ExitCode::from(u8::from(!is_good))
}

/// All tasks.
pub fn tasks() -> Vec<Value> {
    let all: Value = serde_json::from_str(TASKS).unwrap_or_default();
    all["tasks"].as_array().cloned().unwrap_or_default()
}

fn prepare(task: &Value, folder: &Path) -> Result<(), String> {
    let write = |name: &str, text: String| {
        std::fs::write(folder.join(name), text).map_err(|e| format!("{name}: {e}"))
    };
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let ask = task["ask"].as_str().unwrap_or_default();
    write(
        "task.txt",
        format!(
            "{ask}\n\nUse the program medu. Leave the document as document.json and the PDF made from it as result.pdf, both in this folder.\n"
        ),
    )?;
    for (name, text) in task["give"].as_object().into_iter().flatten() {
        write(name, format!("{}\n", text.as_str().unwrap_or_default()))?;
    }
    Ok(())
}

fn small(path: &Path) -> Result<Vec<u8>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let about = std::fs::symlink_metadata(path).map_err(|_| format!("there is no {name}"))?;
    if !about.is_file() || about.len() > MOST {
        return Err(format!("{name} is no file, or too large"));
    }
    std::fs::read(path).map_err(|e| format!("{name}: {e}"))
}

/// What is wrong with the answer in a folder.
pub fn check(task: &Value, folder: &Path) -> Vec<String> {
    let text = match small(&folder.join("document.json")).map(String::from_utf8) {
        Ok(Ok(text)) => text,
        Ok(Err(_)) => return vec!["document.json is not UTF-8".into()],
        Err(e) => return vec![e],
    };
    let given = task["data"].as_str().map(|name| &task["give"][name]);
    let data = given.and_then(|d| serde_json::from_str(d.as_str()?).ok());
    let mut faults = Vec::new();
    let made = match Made::of(&text, data.as_ref()) {
        Ok(made) => made,
        Err(e) => return vec![e],
    };
    match small(&folder.join("result.pdf")) {
        Err(e) => faults.push(e),
        Ok(pdf) if pdf != made.pdf => {
            faults.push("result.pdf was not made from document.json".into());
        }
        Ok(_) => {}
    }
    faults.extend(made.warnings.iter().map(|w| format!("warning: {w}")));
    faults.extend(check_made(task, &made, &text));
    faults
}

/// What a document becomes.
struct Made {
    /// The document with its data filled in.
    json: Value,
    pdf: Vec<u8>,
    pages: usize,
    warnings: Vec<String>,
    /// All words in their order, without room between the lines.
    text: String,
}

impl Made {
    fn of(json: &str, data: Option<&Value>) -> Result<Self, String> {
        let limits = medu::Limits::default();
        let fonts = medu::FontBook::new();
        let files = medu::Files::new();
        let input = medu::Input {
            json,
            data,
            fonts: &fonts,
            files: &files,
            limits: &limits,
        };
        let told = |e: medu::Error| format!("the document has problems: {e}");
        let out = medu::render(&input).map_err(told)?;
        let page = medu::render_html(&input).map_err(told)?;
        let json = medu::expand(json, data, &limits).map_err(told)?;
        Ok(Self {
            json,
            pages: out.pages,
            warnings: out.warnings,
            pdf: out.pdf,
            text: words(&page.html),
        })
    }

    /// All elements of some type, wherever they stand.
    fn all(&self, kinds: &[&str]) -> Vec<&Value> {
        let mut found = Vec::new();
        let mut look = vec![&self.json];
        while let Some(value) = look.pop() {
            if value["type"].as_str().is_some_and(|t| kinds.contains(&t)) {
                found.push(value);
            }
            match value {
                Value::Object(map) => look.extend(map.values().rev()),
                Value::Array(all) => look.extend(all.iter().rev()),
                _ => {}
            }
        }
        found
    }

    /// Whether an amount is shown, with a point or a comma before the cents.
    fn shows(&self, amount: &str) -> bool {
        let plain: String = self.text.chars().filter(|c| !c.is_whitespace()).collect();
        let plain = plain.replace(['.', '\''], ",");
        // Not the end of a larger number.
        plain
            .match_indices(&amount.replace('.', ","))
            .any(|(at, _)| {
                let before = &plain[..at];
                let before = before.strip_suffix(',').unwrap_or(before);
                !before.ends_with(|c: char| c.is_ascii_digit())
            })
    }

    /// Whether the number of each page stands on it, and that of all pages.
    fn numbers_pages(&self) -> (bool, bool) {
        let page = Made {
            json: self.json["page"].clone(),
            pdf: Vec::new(),
            pages: 0,
            warnings: Vec::new(),
            text: String::new(),
        };
        let pattern = page.json["numbering"].as_str().unwrap_or_default();
        let counts = pattern.matches('1').count();
        (
            counts > 0 || !page.all(&["page_number"]).is_empty(),
            counts > 1 || !page.all(&["page_count"]).is_empty(),
        )
    }
}

/// The words of a web page.
fn words(html: &str) -> String {
    let body = html.split_once("<body").map_or(html, |(_, body)| body);
    let mut out = String::new();
    for part in body.split('<').skip(1) {
        let (tag, text) = part.split_once('>').unwrap_or(("", part));
        // Between these parts there is room on the page.
        if !["span", "/span", "b", "/b", "strong", "/strong", "em", "/em"]
            .iter()
            .any(|t| tag.split_whitespace().next() == Some(t))
        {
            out.push(' ');
        }
        out.push_str(text);
    }
    for (sign, means) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
        ("\u{ad}", ""),
    ] {
        out = out.replace(sign, means);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What is missing in a document.
fn check_made(task: &Value, made: &Made, text: &str) -> Vec<String> {
    let mut faults: Vec<String> = Vec::new();
    let low = made.text.to_lowercase();
    for word in task["words"].as_array().into_iter().flatten() {
        let word = word.as_str().unwrap_or_default();
        if !low.contains(&word.to_lowercase()) && !drawn(made, word) {
            faults.push(format!("\"{word}\" is not there"));
        }
    }
    let mut ask = |is_so: bool, fault: &str| {
        if !is_so {
            faults.push(fault.into());
        }
    };
    match task["id"].as_str().unwrap_or_default() {
        "rechnung" => {
            ask(!made.all(&["table"]).is_empty(), "there is no table");
            for amount in ["240.00", "50.00", "290.00", "55.10", "345.10"] {
                // Whole euros may stand without cents.
                let whole = amount.strip_suffix(".00");
                ask(
                    made.shows(amount) || whole.is_some_and(|w| made.shows(w)),
                    &format!("the amount {amount} is not there"),
                );
            }
        }
        "brief" => ask(made.pages == 1, "the letter has more than one page"),
        "report" => {
            ask(
                !made.all(&["outline"]).is_empty(),
                "there is no table of contents",
            );
            ask(
                made.all(&["heading"]).len() >= 3,
                "there are fewer than three headings",
            );
            let right = json!([120.0, 150.0, 90.0, 180.0]);
            let values = |chart: &&Value| {
                let one = &chart["series"][0]["values"];
                let one = one.as_array().into_iter().flatten().map(Value::as_f64);
                json!(one.collect::<Vec<_>>()) == right
            };
            ask(
                made.all(&["chart"]).iter().any(values),
                "there is no chart with the four values",
            );
            ask(made.numbers_pages().0, "the pages have no numbers");
        }
        "template" => {
            for name in ["Anna", "Desk", "Lamp"] {
                ask(
                    !text.contains(name),
                    "the document holds values of the data",
                );
            }
            ask(made.shows("300") && made.shows("340"), "a sum is wrong");
            let other = json!({ "customer": "Otto Muster", "items": [
                { "name": "Chair", "quantity": 4, "price": 25 },
                { "name": "Shelf", "quantity": 1, "price": 70 },
                { "name": "Mirror", "quantity": 3, "price": 11 }
            ] });
            match Made::of(text, Some(&other)) {
                Err(e) => ask(false, &format!("with other data {e}")),
                Ok(made) => {
                    for word in ["Otto Muster", "Chair", "Shelf", "Mirror"] {
                        ask(made.text.contains(word), "other data is not shown");
                    }
                    let sums = made.shows("100") && made.shows("33") && made.shows("203");
                    ask(sums, "with other data a sum is wrong");
                }
            }
        }
        "form" => {
            let fields = made.all(&["field"]);
            let field = |name: &str| {
                let found = fields.iter().find(|f| f["name"] == name);
                found.map_or(Value::Null, |f| (*f).clone())
            };
            let (name, country) = (field("name"), field("country"));
            let is_text = name["kind"].as_str().is_none_or(|k| k == "text");
            ask(
                is_text && name["required"] == true,
                "there is no field \"name\" that has to be filled in",
            );
            let options = country["options"].to_string();
            let has_all = ["Germany", "Austria", "Switzerland"]
                .iter()
                .all(|o| options.contains(o));
            ask(
                country["kind"] == "choice" && has_all && country["value"].is_string(),
                "there is no list \"country\" with the three choices and one chosen",
            );
            ask(
                field("newsletter")["kind"] == "checkbox",
                "there is no box \"newsletter\"",
            );
        }
        "e-invoice" => {
            // What is in it was checked when the PDF was made.
            let invoice = &made.json["pdf"]["e_invoice"];
            ask(
                invoice["number"] == "2027-0001",
                "the number in the data is wrong",
            );
            ask(
                invoice["seller"]["vat_id"] == "DE123456789",
                "the VAT number is missing",
            );
            let items = invoice["items"].as_array().into_iter().flatten();
            let sum: f64 = items
                .map(|i| {
                    let number = |key: &str| i[key].as_f64().unwrap_or(0.0);
                    number("quantity") * number("price") * (1.0 + number("tax_rate"))
                })
                .sum();
            ask(
                (sum - 1190.0).abs() < 0.005,
                "the data does not come to 1190 euros",
            );
            ask(
                made.shows("1190") || made.shows("1,190"),
                "the page does not show 1190 euros",
            );
        }
        "formula" => {
            let labels: Vec<&Value> = made
                .all(&["equation"])
                .into_iter()
                .filter(|e| {
                    let style = &made.json["styles"]["equation"]["numbering"];
                    let own = e["numbering"].as_str().or(style.as_str());
                    own.is_some_and(|n| n.contains('('))
                })
                .map(|e| &e["label"])
                .filter(|l| l.is_string())
                .collect();
            ask(
                !labels.is_empty(),
                "there is no formula with a number in brackets and a label",
            );
            ask(
                made.all(&["ref"])
                    .iter()
                    .any(|r| labels.contains(&&r["to"])),
                "no sentence refers to the formula",
            );
        }
        "vertrag" => {
            for (i, word) in ["Gegenstand", "Vergütung", "Laufzeit", "Schlussbestimmungen"]
                .iter()
                .enumerate()
            {
                ask(
                    made.text.contains(&format!("§ {} {word}", i + 1)),
                    "a heading has not its number",
                );
            }
            ask(!text.contains("§ 2"), "the numbers are written by hand");
            let (page, all) = made.numbers_pages();
            ask(
                page && all,
                "the footer does not say which page it is of how many",
            );
        }
        "mend" => {
            ask(!made.all(&["table"]).is_empty(), "there is no table");
            let heading = made.all(&["heading"]);
            let color = heading.first().and_then(|h| h["color"].as_str());
            ask(
                color.is_some_and(|c| ["navy", "#000080", "#001f3f"].contains(&c)),
                "the heading is not navy blue",
            );
        }
        _ => ask(false, "this task has no check"),
    }
    faults.dedup();
    faults
}

/// Whether a word stands in a chart, which is a picture on a web page.
fn drawn(made: &Made, word: &str) -> bool {
    let charts = made.all(&["chart", "diagram"]);
    charts.iter().any(|c| c.to_string().contains(word))
}
