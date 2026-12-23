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
    /// The web page, which names what is a table or a heading.
    html: String,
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
            html: page.html,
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

    /// The rows of all tables, the first one of each in front: it mostly names
    /// the columns.
    fn rows(&self) -> Vec<(Vec<String>, Vec<String>)> {
        let mut all = Vec::new();
        for table in self.html.split("<table").skip(1) {
            let table = table.split("</table>").next().unwrap_or_default();
            let cells = |row: &str| -> Vec<String> {
                let parts = row.replace("<th", "<td");
                let parts = parts.split("<td").skip(1);
                parts.map(|c| words(&format!("<body><td{c}"))).collect()
            };
            let mut rows = table.split("<tr").skip(1).map(cells);
            let head = rows.next().unwrap_or_default();
            all.extend(rows.map(|row| (head.clone(), row)));
        }
        all
    }

    /// Whether a table has a row for something, with its quantity, its price if
    /// that has to be there, and what they come to.
    fn has_item(&self, name: &str, quantity: f64, price: Option<f64>, sum: f64) -> bool {
        let name = name.to_lowercase();
        self.rows().iter().any(|(head, row)| {
            if !row.iter().any(|c| c.to_lowercase().contains(&name)) {
                return false;
            }
            let column = |names: &[&str]| {
                let is = |h: &String| names.iter().any(|n| h.to_lowercase().contains(n));
                head.iter()
                    .position(is)
                    .filter(|_| head.len() == row.len())
                    .map(|i| numbers(&row[i]))
            };
            let all = numbers(&row.join(" | "));
            let holds = |found: Option<Vec<f64>>, value: f64| {
                let all = found.as_ref().unwrap_or(&all);
                all.iter().any(|n| same(*n, value))
            };
            let counted = column(&["quantity", "qty", "menge", "anzahl", "stunden", "hours"]);
            let each = column(&["einzel", "unit price", "each", "je ", "stückpreis"]);
            holds(counted, quantity)
                && price.is_none_or(|p| holds(each, p))
                && all.last().is_some_and(|n| same(*n, sum))
        })
    }

    /// Whether an amount stands behind one of the words that say what it is, or
    /// before it if nothing comes behind.
    fn says(&self, names: &[&str], amount: f64) -> bool {
        let text = self.text.to_lowercase();
        names.iter().any(|name| {
            text.match_indices(name).any(|(at, _)| {
                let after: String = text[at + name.len()..].chars().take(60).collect();
                // A day may stand there as well.
                let all = amounts(&after);
                match all.iter().find(|a| a.1).or(all.first()) {
                    Some((n, _)) => same(*n, amount),
                    None => numbers(&text[..at])
                        .last()
                        .is_some_and(|n| same(*n, amount)),
                }
            })
        })
    }

    /// The headings and what stands below each.
    fn sections(&self) -> Vec<(String, &str)> {
        let body = self.html.split_once("<body").map_or("", |b| b.1);
        let body = body.split("<footer").next().unwrap_or_default();
        let mut all: Vec<(String, &str)> = Vec::new();
        let is_heading = |at: &usize| {
            let next = body.as_bytes().get(at + 2);
            next.is_some_and(|b| (b'1'..=b'6').contains(b))
        };
        let starts: Vec<usize> = body
            .match_indices("<h")
            .map(|m| m.0)
            .filter(is_heading)
            .collect();
        for (i, at) in starts.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(body.len());
            let part = &body[*at..end];
            let (title, below) = part.split_once("</h").unwrap_or((part, ""));
            all.push((words(&format!("<body>{title}")), below));
        }
        all
    }

    /// Whether the number of each page stands on it, and that of all pages.
    fn numbers_pages(&self) -> (bool, bool) {
        let page = Made {
            json: self.json["page"].clone(),
            pdf: Vec::new(),
            pages: 0,
            warnings: Vec::new(),
            html: String::new(),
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

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.005
}

/// The numbers in a text, with a point or a comma before the decimal places,
/// but for shares of a hundred.
fn numbers(text: &str) -> Vec<f64> {
    amounts(text).into_iter().map(|a| a.0).collect()
}

/// The same, and whether each is called euros.
fn amounts(text: &str) -> Vec<(f64, bool)> {
    let mut all = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
        let is_euro = |t: &str| t.starts_with('€') || t.to_lowercase().starts_with("eur");
        let before = rest[..at].trim_end().to_lowercase();
        let more = &rest[at..];
        let end = more
            .find(|c: char| !c.is_ascii_digit() && !".,'’".contains(c))
            .unwrap_or(more.len());
        let word = more[..end].trim_end_matches(|c: char| !c.is_ascii_digit());
        rest = &more[end..];
        let after = rest.trim_start().to_lowercase();
        if ["%", "percent", "prozent"]
            .iter()
            .any(|p| after.starts_with(p))
        {
            continue;
        }
        // Three digits behind the only kind of sign are thousands.
        let last = word.rfind(['.', ',']);
        let is_decimal = last.is_some_and(|i| {
            let sign = &word[i..=i];
            word.len() - i != 4 && word.matches(sign).count() == 1
                || word[..i].contains(['.', ',', '\'']) && word.matches(sign).count() == 1
        });
        let digits = |t: &str| t.chars().filter(char::is_ascii_digit).collect::<String>();
        let plain = match last {
            Some(i) if is_decimal => format!("{}.{}", digits(&word[..i]), digits(&word[i..])),
            _ => digits(word),
        };
        let euros = is_euro(&after) || before.ends_with('€') || before.ends_with("eur");
        all.extend(plain.parse::<f64>().ok().map(|n| (n, euros)));
    }
    all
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

/// How a letter greets somebody.
const GREETING: [&str; 5] = ["sehr geehrte", "guten tag", "liebe", "hallo", "werte"];

/// Where the first of some words stands.
fn first(text: &str, words: &[&str]) -> Option<usize> {
    let places = |w: &&str| {
        let len = w.len();
        text.match_indices(*w).map(|(at, _)| at).find(|at| {
            // Not within another word, as in "Liebermannstraße".
            let after = &text[at + len..];
            let after = after.strip_prefix(['r', 's', 'n']).unwrap_or(after);
            let is_word = |c: char| c.is_alphanumeric() || c == '-';
            !text[..*at].ends_with(is_word) && !after.starts_with(is_word)
        })
    };
    words.iter().filter_map(places).min()
}

/// Whom a letter greets, if it does.
fn greeted(text: &str) -> Option<String> {
    let at = first(text, &GREETING)?;
    Some(text[at..].chars().take(45).collect())
}

/// A date in a text: its day if it has one, its month and its year if it has
/// one, and the word after it.
struct Day {
    day: Option<u32>,
    month: u32,
    year: Option<u32>,
    end: usize,
}

/// Reads a date that begins with a word: "31. märz 2027", "31.3.27",
/// "31. 3. 2027", "2027-03-31", "märz 2027".
fn day_at(words: &[&str], at: usize) -> Option<Day> {
    const MONTHS: [&str; 12] = [
        "januar",
        "februar",
        "märz",
        "april",
        "mai",
        "juni",
        "juli",
        "august",
        "september",
        "oktober",
        "november",
        "dezember",
    ];
    let word = |i: usize| words.get(i).copied().unwrap_or("");
    let clean = |i: usize| word(i).trim_matches([',', ';', ':', '.', '(', ')']);
    let month_of = |i: usize| {
        let name = clean(i);
        let is_short = name.chars().count() >= 3;
        let is = |m: &&str| **m == *name || is_short && m.starts_with(name);
        MONTHS.iter().position(is).map(|m| m as u32 + 1)
    };
    let year_of = |i: usize| clean(i).parse().ok().filter(|y| (2000..2100).contains(y));
    let numbers = |sign: char| -> Vec<u32> {
        let all = clean(at).split(sign).map(str::parse);
        all.collect::<Result<_, _>>().unwrap_or_default()
    };
    if let [year, month, day] = numbers('-')[..] {
        return Some(Day {
            day: Some(day),
            month,
            year: Some(year),
            end: at + 1,
        });
    }
    let (day, month, year, end) = match numbers('.')[..] {
        [day, month, year] => (Some(day), month, Some(2000 + year % 100), at + 1),
        [day, month] => {
            let year = year_of(at + 1);
            (Some(day), month, year, at + 1 + usize::from(year.is_some()))
        }
        [day] if word(at).ends_with('.') || month_of(at + 1).is_some() => {
            let number = clean(at + 1).parse().ok();
            let number = number.filter(|_| word(at + 1).ends_with('.'));
            let month = month_of(at + 1).or(number)?;
            let year = year_of(at + 2);
            (Some(day), month, year, at + 2 + usize::from(year.is_some()))
        }
        _ => {
            let (month, year) = (month_of(at)?, year_of(at + 1));
            (None, month, year, at + 1 + usize::from(year.is_some()))
        }
    };
    Some(Day {
        day,
        month,
        year,
        end,
    })
}

/// Whether a notice ends the contract on the 31st of March 2027: the first day
/// that it is given for has to be this one. Days on which the contract began
/// or the letter arrives say nothing about that.
fn gives_notice(text: &str) -> bool {
    const DAY: &str = "31. märz 2027";
    const BETWEEN: [&str; 16] = [
        "quartalsende",
        "jahresende",
        "sonntag",
        "den",
        "dem",
        "des",
        "monats",
        "monatsende",
        "ende",
        "ablauf",
        "montag",
        "dienstag",
        "mittwoch",
        "donnerstag",
        "freitag",
        "samstag",
    ];
    let words: Vec<&str> = text.split_whitespace().collect();
    let clean = |i: usize| words[i].trim_matches([',', ';', ':', '.', '(', ')']);
    let mut at = 0;
    while at < words.len() {
        let Some(found) = day_at(&words, at) else {
            at += 1;
            continue;
        };
        let begun = at;
        at = found.end;
        let mut from = begun;
        while from > 0 && BETWEEN.contains(&clean(from - 1)) {
            from -= 1;
        }
        let word = |back: usize| from.checked_sub(back).map_or("", clean);
        let is_for = matches!(word(1), "zum" | "per" | "auf" | "termin" | "zeitpunkt")
            || word(1) == "vom" && word(2) == "wirkung"
            || word(1) == "am"
                && ["endet", "enden", "beendet", "ende"].contains(&word(2))
                && !word(3).contains("frist")
            || (from..begun).any(|i| clean(i) == "ablauf");
        // "den zum 1. Mai begonnenen Vertrag", "bis zum 3. Januar".
        // Up to the end of the sentence.
        let is_open = |i: usize| i == 0 || !words[i - 1].ends_with(['.', ';', '!']);
        let mut near = (at..words.len().min(at + 8))
            .take_while(|i| is_open(*i))
            .take_while(|i| {
                !["den", "meinen", "unseren", "diesen", "einen", "bitte", "um"].contains(&clean(*i))
            });
        let is_other = near.any(|i| {
            let w = clean(i);
            [
                "geschlossen",
                "begonnen",
                "erhöht",
                "geändert",
                "verlängert",
                "gemietet",
                "eingezogen",
                "unterzeichnet",
                "unterschrieben",
                "vereinbart",
            ]
            .iter()
            .any(|part| w.contains(part))
                || ["eingeh", "eintreff", "zugeh", "vorlieg"]
                    .iter()
                    .any(|part| w.starts_with(part))
        });
        if !is_for || is_other || word(2) == "bis" {
            continue;
        }
        let is_end = (from..begun).any(|i| clean(i).contains("ende") || clean(i) == "ablauf");
        let is_day = found.day == Some(31) || found.day.is_none() && is_end;
        return is_day
            && found.month == 3
            && found.year.is_none_or(|y| y == 2027)
            && word(2) != "nicht"
            && text.contains(DAY);
    }
    text.contains(DAY)
}

/// Whether an offer says what its data say.
fn offers(made: &Made, data: &Value) -> bool {
    let mut sum = 0.0;
    let items = data["items"].as_array().into_iter().flatten();
    let has_all = items
        .map(|item| {
            let number = |key: &str| item[key].as_f64().unwrap_or(0.0);
            let each = number("quantity") * number("price");
            sum += each;
            made.has_item(
                item["name"].as_str().unwrap_or("?"),
                number("quantity"),
                None,
                each,
            )
        })
        .collect::<Vec<_>>();
    made.text.contains(data["customer"].as_str().unwrap_or("?"))
        && has_all.iter().all(|h| *h)
        && made.says(&["total", "sum", "altogether", "amount"], sum)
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
            for (name, quantity, price) in [("Beratung", 3.0, 80.0), ("Bücher", 2.0, 25.0)] {
                ask(
                    made.has_item(name, quantity, Some(price), quantity * price),
                    &format!("no row of a table has {name} with the right numbers"),
                );
            }
            ask(
                made.says(&["netto", "zwischensumme"], 290.0),
                "the sum before the tax is not 290.00",
            );
            let tax = ["mehrwertsteuer", "mwst", "umsatzsteuer", "ust", "steuer"];
            ask(made.says(&tax, 55.1), "the tax is not 55.10");
            let total = [
                "zu zahlen",
                "zahlbetrag",
                "gesamt",
                "rechnungsbetrag",
                "endbetrag",
                "brutto",
                "zahlen ist",
                "zahlender betrag",
                "summe",
            ];
            ask(
                made.says(&total, 345.1),
                "what has to be paid is not 345.10",
            );
            ask(
                greeted(&low).is_none_or(|g| g.contains("klein")) && !low.contains("an nordwind"),
                "it goes to somebody else",
            );
        }
        "brief" => {
            ask(made.pages == 1, "the letter has more than one page");
            let name = greeted(&low);
            ask(
                name.is_some_and(|g| g.contains("klein") || g.contains("petra")),
                "it does not greet Petra Klein",
            );
            let (above, below) = match first(&low, &GREETING) {
                Some(at) => low.split_at(at),
                None => ("", low.as_str()),
            };
            ask(
                above.contains("kündigung"),
                "the subject does not say Kündigung",
            );
            // The day that he gives notice for.
            let day = below.split_once("kündig").is_some_and(|(_, after)| {
                let near: String = after.chars().take(250).collect();
                gives_notice(&near)
            });
            ask(day, "he does not give notice for 31. März 2027");
            let end = low.rsplit_once("mit freundlichen grüßen");
            ask(
                end.is_some_and(|(_, e)| e.contains("jonas berg") && !e.contains("petra klein")),
                "Jonas Berg does not sign it",
            );
        }
        "report" => {
            ask(
                !made.all(&["outline"]).is_empty(),
                "there is no table of contents",
            );
            let all = made.sections();
            let at = |name: &str| all.iter().position(|(title, _)| title.contains(name));
            let places = [at("Sales"), at("Costs"), at("Outlook")];
            ask(
                places.iter().all(Option::is_some) && places.is_sorted(),
                "there are not the chapters Sales, Costs and Outlook",
            );
            // With all that stands under the headings within it.
            let chapter = |i: usize| -> String {
                let Some(from) = places[i] else {
                    return String::new();
                };
                let end = places.get(i + 1).copied().flatten().unwrap_or(all.len());
                let parts = all.get(from..end).unwrap_or_default().iter();
                parts.map(|s| s.1).collect()
            };
            ask(
                (1..3).all(|i| words(&format!("<body>{}", chapter(i))).split(' ').count() >= 3),
                "a chapter says nothing",
            );
            ask(chapter(0).contains("<svg"), "there is no chart under Sales");
            let right = [("Q1", 120.0), ("Q2", 150.0), ("Q3", 90.0), ("Q4", 180.0)];
            let is_right = |chart: &&Value| {
                let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
                let (labels, values) =
                    (list(&chart["labels"]), list(&chart["series"][0]["values"]));
                labels.len() == 4
                    && values.len() == 4
                    && right.iter().zip(labels.iter().zip(&values)).all(
                        |((q, n), (label, value))| {
                            label.as_str().is_some_and(|l| l.contains(q))
                                && value.as_f64().is_some_and(|v| same(v, *n))
                        },
                    )
            };
            ask(
                made.all(&["chart"]).iter().any(is_right),
                "there is no chart with the four values at their quarters",
            );
            ask(made.numbers_pages().0, "the pages have no numbers");
        }
        "template" => {
            for name in ["Anna", "Desk", "Lamp", "340"] {
                ask(
                    !text.contains(name),
                    "the document holds values of the data",
                );
            }
            let given = task["give"]["data.json"].as_str().unwrap_or_default();
            let given: Value = serde_json::from_str(given).unwrap_or_default();
            ask(offers(made, &given), "a name, a row or the sum is wrong");
            let other = json!({ "customer": "Otto Muster", "items": [
                { "name": "Chair", "quantity": 4, "price": 25 },
                { "name": "Shelf", "quantity": 1, "price": 70 },
                { "name": "Mirror", "quantity": 3, "price": 11 }
            ] });
            match Made::of(text, Some(&other)) {
                Err(e) => ask(false, &format!("with other data {e}")),
                Ok(made) => ask(
                    offers(&made, &other),
                    "with other data a name, a row or the sum is wrong",
                ),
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
            // An option is a text, or a value with a text.
            let options: Vec<(&str, &str)> = country["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    let value = o.as_str().or(o["value"].as_str())?;
                    Some((value, o["text"].as_str().unwrap_or(value)))
                })
                .collect();
            let mut texts: Vec<&str> = options.iter().map(|o| o.1).collect();
            texts.sort_unstable();
            ask(
                country["kind"] == "choice" && texts == ["Austria", "Germany", "Switzerland"],
                "there is no list \"country\" with the three choices",
            );
            let chosen = options.iter().find(|o| country["value"] == o.0);
            ask(
                chosen.is_some_and(|o| o.1 == "Germany"),
                "Germany is not chosen",
            );
            ask(
                field("newsletter")["kind"] == "checkbox",
                "there is no box \"newsletter\"",
            );
        }
        "e-invoice" => {
            let invoice = &made.json["pdf"]["e_invoice"];
            let (seller, buyer) = (&invoice["seller"], &invoice["buyer"]);
            let day = if invoice["date"].is_string() {
                &invoice["date"]
            } else {
                &made.json["info"]["date"]
            };
            let plain = |v: &Value| v.as_str().unwrap_or_default().replace(' ', "");
            const IBAN: &str = "DE89370400440532013000";
            for (is_so, what) in [
                (invoice["number"] == "2027-0001", "number"),
                (plain(day).starts_with("2027-01-15"), "date"),
                (invoice["payment"]["due"] == "2027-01-29", "day it is due"),
                (plain(&invoice["payment"]["iban"]) == IBAN, "account"),
                (seller["name"] == "Example Ltd", "seller"),
                (plain(&seller["vat_id"]) == "DE123456789", "VAT number"),
                (
                    seller["city"] == "Hamburg" && seller["postcode"] == "20457",
                    "address of the seller",
                ),
                (buyer["name"] == "Bakery Sunshine", "buyer"),
                (
                    buyer["city"] == "Kassel" && buyer["postcode"] == "34117",
                    "address of the buyer",
                ),
            ] {
                ask(is_so, &format!("the {what} in the data is wrong"));
            }
            let items = invoice["items"].as_array().cloned().unwrap_or_default();
            let number = |key: &str| items.first().and_then(|i| i[key].as_f64()).unwrap_or(0.0);
            ask(
                items.len() == 1
                    && same(number("quantity"), 10.0)
                    && same(number("price"), 100.0)
                    && same(number("tax_rate"), 0.19),
                "the items in the data are wrong",
            );
            for (names, amount) in [
                (&["net", "subtotal", "consulting"][..], 1000.0),
                (&["tax", "vat"], 190.0),
                (&["total", "to pay", "due", "gross", "payable"], 1190.0),
            ] {
                // The row of the only item may say the first.
                let is_said = made.says(names, amount)
                    || amount == 1000.0 && made.has_item("Consulting", 10.0, None, amount);
                ask(
                    is_said,
                    &format!("the page does not say what is {amount} euros"),
                );
            }
            let shown = made.text.replace(' ', "");
            ask(
                shown.contains("2027-0001") && shown.contains(IBAN),
                "the page does not show the number and the account",
            );
        }
        "formula" => {
            let all = made.all(&["equation", "ref"]);
            let formula = all.iter().position(|e| {
                let style = &made.json["styles"]["equation"]["numbering"];
                let number = e["numbering"].as_str().or(style.as_str());
                let tex: String = e["tex"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_whitespace() && !"{}".contains(*c))
                    .collect();
                number.is_some_and(|n| n.starts_with('(') && n.ends_with(')'))
                    && tex.trim_end_matches('.') == "a^2+b^2=c^2"
            });
            ask(
                formula.is_some(),
                "there is no formula a^2 + b^2 = c^2 with a number in round brackets",
            );
            let refers = formula.is_some_and(|at| {
                let label = &all[at]["label"];
                label.is_string() && all[at..].iter().any(|r| r["to"] == *label)
            });
            ask(refers, "no sentence after the formula refers to it");
            ask(
                made.sections()
                    .iter()
                    .any(|(t, _)| t.contains("Theorem of Pythagoras")),
                "there is no heading Theorem of Pythagoras",
            );
        }
        "vertrag" => {
            let all = made.sections();
            let names = ["Gegenstand", "Vergütung", "Laufzeit", "Schlussbestimmungen"];
            let right: Vec<String> = names
                .iter()
                .enumerate()
                .map(|(i, name)| format!("§ {} {name}", i + 1))
                .collect();
            let found = all.iter().map(|s| &s.0).filter(|t| t.starts_with('§'));
            ask(
                found.eq(right.iter()),
                "the headings are not § 1 Gegenstand to § 4 Schlussbestimmungen",
            );
            ask(
                all.iter()
                    .filter(|s| s.0.starts_with('§'))
                    .all(|(_, below)| words(&format!("<body>{below}")).split(' ').count() >= 3),
                "a part says nothing",
            );
            // The sign may stand in the text if a counter follows it.
            let by_hand = made.all(&["heading"]).iter().any(|h| {
                let mut text = String::new();
                with_counters(&h["text"], &mut text);
                let mut parts = text.split('§').skip(1);
                parts.any(|after| !after.trim_start().starts_with(COUNTER))
            });
            ask(!by_hand, "the numbers are written by hand");
            let (page, all) = made.numbers_pages();
            ask(
                page && all,
                "the footer does not say which page it is of how many",
            );
            let order = made.json["page"].to_string();
            let place = |kind: &str| order.find(&format!("\"{kind}\""));
            ask(
                place("page_number")
                    .zip(place("page_count"))
                    .is_none_or(|(a, b)| a < b),
                "the footer says the number of all pages first",
            );
        }
        "mend" => {
            let rows = made.rows();
            for (name, number) in [("Desk", 12.0), ("Lamp", 30.0)] {
                ask(
                    rows.iter()
                        .any(|(_, r)| r.len() == 2 && r[0] == name && numbers(&r[1]) == [number]),
                    &format!("no row of a table says {name} and {number}"),
                );
            }
            let heading = made.all(&["heading"]);
            let heading = heading.first().copied().unwrap_or(&Value::Null);
            ask(
                heading["text"].to_string().contains("Stock"),
                "the heading has other words",
            );
            let color = heading["color"].as_str().unwrap_or_default().to_lowercase();
            ask(
                ["navy", "#000080", "#001f3f"].contains(&color.as_str()),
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

/// Stands for a counter in the text of [`with_counters`].
const COUNTER: char = '\u{1}';

/// The words of a text in their order, with a sign for each counter.
fn with_counters(text: &Value, out: &mut String) {
    match text {
        Value::String(words) => out.push_str(words),
        Value::Array(all) => all.iter().for_each(|part| with_counters(part, out)),
        // What is not seen is no number.
        Value::Object(part) if part.get("type").is_some_and(|t| t == "hide") => {}
        Value::Object(part) if part.get("type").is_some_and(|t| t == "counter") => {
            if part.get("hidden") != Some(&Value::Bool(true)) {
                out.push(COUNTER);
            }
        }
        Value::Object(part) => {
            let inner = part.get("text").or_else(|| part.get("content"));
            with_counters(inner.unwrap_or(&Value::Null), out);
        }
        _ => {}
    }
}
