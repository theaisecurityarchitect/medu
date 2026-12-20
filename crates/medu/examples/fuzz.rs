//! Looks for input that breaks Medu. It changes what it has at random, keeps
//! what reaches a place in the program that nothing reached before, and goes on
//! from there. The compiler counts the places; nothing but Rust is needed:
//!
//! ```sh
//! LLVM_PROFILE_FILE=/dev/null RUSTFLAGS="-C instrument-coverage" CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true \
//! CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true \
//!     cargo build --release --example fuzz --target-dir /tmp/fuzz-build
//! /tmp/fuzz-build/release/examples/fuzz seed /tmp/fuzz
//! /tmp/fuzz-build/release/examples/fuzz look /tmp/fuzz 60        # minutes
//! /tmp/fuzz-build/release/examples/fuzz run document some-file   # once more
//! ```
//!
//! `/tmp/fuzz/seen/<kind>` holds the input to begin with, also files of your
//! own; `/tmp/fuzz/found` gets what broke something. With `key.pem` and
//! `chain.pem` in the folder each PDF is signed as well; `FUZZ_PDF` names a file
//! for one that cannot be, `FUZZ_KINDS` the kinds to look at, such as `page,font`.
//! `FUZZ_TRUST` names a folder for `checked` and `list`: with `trust.pem`, and
//! `good.pdf`, which is looked at with each changed list or answer.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use medu::sign::{Signer, Signing, Trust, verify};
use medu::{Error, Files, FontBook, Input, Limits, PageFormat, PageOptions};
use serde_json::{Value, json};

/// What is read: documents, and the files that they may name.
const KINDS: [&str; 13] = [
    "document",
    "template",
    "drawing",
    "picture",
    "page",
    "font",
    "literature",
    "table",
    "signed",
    "time",
    "form",
    "checked",
    "list",
];

/// How long one input may take in this slow build.
const LONG: Duration = Duration::from_secs(60);
/// How much memory may be used for one, in KiB.
const MUCH: u64 = 4 * 1024 * 1024;
/// How many are tried at once.
const BATCH: usize = 16;
/// Where the sum of a signature goes in the answer of a time service.
const MARK: &[u8] = b"0123456789abcdef0123456789abcdef";
/// What no input may make Medu say.
const BROKEN: &str = "stopped unexpectedly";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["seed", folder] => seed(Path::new(folder)),
        ["look", folder, minutes] => {
            let minutes: u64 = minutes.parse().expect("a number of minutes");
            look(Path::new(folder), Duration::from_secs(60 * minutes));
        }
        ["run", kind, ref files @ ..] => {
            for (i, file) in files.iter().enumerate() {
                println!("{i}");
                let data = std::fs::read(file).expect("a file");
                if let Err(e) = run(kind, &data, &keys(Path::new(file))) {
                    eprintln!("{file}: {e}");
                    std::process::exit(101);
                }
            }
        }
        _ => eprintln!("fuzz seed <folder> | look <folder> <minutes> | run <kind> <file>..."),
    }
}

/// The key and the certificates in one of the folders around a file.
fn keys(file: &Path) -> Option<Signer> {
    file.ancestors().skip(1).find_map(|folder| {
        let read = |name| std::fs::read_to_string(folder.join(name)).ok();
        let (key, chain) = (read("key.pem"), read("chain.pem"));
        if key.is_none() && chain.is_none() {
            return None;
        }
        let signer = Signer::from_pem(&key.unwrap_or_default(), &chain.unwrap_or_default());
        // Without it nothing would be signed, and nobody would notice.
        Some(signer.expect("a key and certificates that can be used"))
    })
}

// ---------------------------------------------------------------- one input

/// Gives an input to what reads it. What it refuses is fine.
fn run(kind: &str, data: &[u8], signer: &Option<Signer>) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    let mut files = Files::new();
    let mut with = |name: &str, content: Value| {
        files.insert(name, data.to_vec());
        json!({ "medu": 1, "content": content }).to_string()
    };
    let image = |name: &str| json!([{ "type": "image", "src": name, "alt": "x" }]);
    let (mut fonts, mut values) = (FontBook::new(), None);
    let json = match kind {
        "document" => text.into_owned(),
        "template" => {
            let (document, more) = text.split_once('\0').unwrap_or((&text, ""));
            values = serde_json::from_str(more).ok();
            document.to_owned()
        }
        "drawing" => with("x.svg", image("x.svg")),
        "picture" => with("x.png", image("x.png")),
        "page" => with("x.pdf", image("x.pdf")),
        "literature" => with(
            "x.bib",
            json!(["See ", { "type": "cite", "key": "a" },
                { "type": "bibliography", "sources": ["x.bib"], "all": true }]),
        ),
        "font" => {
            fonts = FontBook::empty();
            if fonts.add(data.to_vec()) == 0 {
                return Ok(());
            }
            let words = "Office fi ffl AVATAR äöü 123 ½ c\u{327}\u{301} עברית";
            json!({ "medu": 1, "content": [words, { "type": "equation",
                "tex": "\\sqrt{\\frac{a}{b}} + \\left( \\sum_{i=1}^n x_i \\right)" }] })
            .to_string()
        }
        "table" => {
            let _ = medu::csv::read(data, medu::csv::CsvOptions::default());
            return Ok(());
        }
        "signed" => {
            return match signer {
                // What can be signed once can be signed again.
                Some(signer) => sign(data, signer).map_or(Ok(()), |pdf| signs(&pdf, signer)),
                None => Ok(()),
            };
        }
        "time" => return times(data, signer),
        "form" => {
            let mut image = image("x.pdf");
            image[0]["fields"] = json!(true);
            with("x.pdf", image)
        }
        "checked" | "list" => return checks(kind, data),
        _ => return Err("no such kind".into()),
    };
    let limits = Limits {
        max_time: Some(Duration::from_secs(10)),
        max_pages: 40,
        max_image_pixels: 4_000_000,
        max_total_image_pixels: 8_000_000,
        max_page_pixels: 4_000_000,
        ..Limits::default()
    };
    let input = Input {
        json: &json,
        data: values.as_ref(),
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let fine = |error: Option<Error>| match error {
        Some(e) if e.to_string().contains(BROKEN) => Err(e.to_string()),
        _ => Ok(()),
    };
    match (medu::render(&input), signer) {
        // Where it is said that this is not possible, it need not be.
        (Ok(made), _) if made.warnings.iter().any(|w| w.contains("cannot be signed")) => {}
        (Ok(made), Some(signer)) if !is_locked(&made.pdf) => signs(&made.pdf, signer)?,
        (Ok(_), _) => {}
        (Err(e), _) => return fine(Some(e)),
    }
    fine(medu::render_html(&input).err())?;
    let format = if data.len().is_multiple_of(2) {
        PageFormat::Svg
    } else {
        PageFormat::Png { ppi: 72.0 }
    };
    let options = PageOptions {
        format,
        ..PageOptions::default()
    };
    fine(medu::render_pages(&input, &options, &mut |_, _, _| Ok(())).err())
}

fn is_locked(pdf: &[u8]) -> bool {
    pdf.windows(9).any(|w| w == b"/Encrypt ") || pdf.windows(10).any(|w| w == b"/Encrypt<<")
}

fn sign(pdf: &[u8], signer: &Signer) -> Result<Vec<u8>, String> {
    let about = Signing {
        date: date(),
        ..Signing::default()
    };
    medu::sign::sign(pdf, signer, &about)
}

/// What Medu wrote can be signed, unless it is said why not.
fn signs(pdf: &[u8], signer: &Signer) -> Result<(), String> {
    match sign(pdf, signer) {
        Err(e) => {
            if let Ok(place) = std::env::var("FUZZ_PDF") {
                let _ = std::fs::write(place, pdf);
            }
            Err(format!("its own PDF: {e}"))
        }
        Ok(_) => Ok(()),
    }
}

/// A day on which the certificate is valid.
fn date() -> String {
    std::env::var("FUZZ_DATE").unwrap_or_else(|_| "2026-12-20T12:00:00Z".into())
}

/// Answers of a time service.
fn times(answer: &[u8], signer: &Option<Signer>) -> Result<(), String> {
    let Some(signer) = signer else { return Ok(()) };
    let json = r#"{"medu":1,"content":["x"]}"#;
    let made = medu::render_pdf(json, &FontBook::new(), &Limits::default());
    let about = Signing {
        date: date(),
        wants_time: true,
        ..Signing::default()
    };
    let pdf = medu::sign::sign(&made.map_err(|e| e.to_string())?.pdf, signer, &about)?;
    // The question changes each time, so the sum in the answer is put right.
    let question = medu::sign::time_request(&pdf)?;
    let sum = question.len().saturating_sub(35);
    let mut answer = answer.to_vec();
    if let Some(at) = answer.windows(32).position(|w| w == MARK)
        && let Some(sum) = question.get(sum..sum + 32)
    {
        answer[at..at + 32].copy_from_slice(sum);
    }
    let _ = medu::sign::add_time(&pdf, &answer);
    Ok(())
}

// --------------------------------------------------------------- what to try

/// A small generator of noise.
struct Noise(u64);

impl Noise {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }

    fn pick<'t, T>(&mut self, all: &'t [T]) -> Option<&'t T> {
        all.get(self.below(all.len()))
    }
}

/// What was seen of one kind, and what it is made of.
#[derive(Default)]
struct Seen {
    all: Vec<Vec<u8>>,
    /// Values by the key they stand under.
    values: BTreeMap<String, Vec<Value>>,
    keys: Vec<String>,
    /// Words, numbers and names in files that are text.
    words: Vec<Vec<u8>>,
    known: HashSet<Vec<u8>>,
}

impl Seen {
    fn add(&mut self, kind: &str, data: Vec<u8>) {
        if is_json(kind) {
            for part in data.split(|b| *b == 0) {
                if let Ok(value) = serde_json::from_slice(part) {
                    self.gather(&value);
                }
            }
        } else {
            for word in data.split(|b| !(b.is_ascii_alphanumeric() || b"-_:.#%".contains(b))) {
                let is_word = (2..=24).contains(&word.len());
                if is_word && self.words.len() < 20_000 && self.known.insert(word.to_vec()) {
                    self.words.push(word.to_vec());
                }
            }
        }
        self.all.push(data);
    }

    fn gather(&mut self, value: &Value) {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    let list = self.values.entry(key.clone()).or_insert_with(|| {
                        self.keys.push(key.clone());
                        Vec::new()
                    });
                    if list.len() < 60 && !list.contains(value) {
                        list.push(value.clone());
                    }
                    self.gather(value);
                }
            }
            Value::Array(list) => list.iter().for_each(|v| self.gather(v)),
            _ => {}
        }
    }

    /// Something that stood in a document before.
    fn value(&self, noise: &mut Noise) -> Value {
        let odd = [
            json!(null),
            json!(-1),
            json!(0),
            json!(0.1),
            json!(1e308),
            json!(4294967296u64),
            json!("-1e30pt"),
            json!("1e-9pt"),
            json!("100%"),
            json!("3fr"),
            json!(""),
            json!("auto"),
            json!([]),
            json!({}),
            json!("{{a.b | upper}}"),
            json!("\u{202e}\u{5d0}\u{5d1} abc \u{301}\u{200d}"),
        ];
        let key = noise.pick(&self.keys);
        match key.and_then(|k| self.values.get(k)) {
            Some(list) if noise.below(4) > 0 => noise.pick(list).cloned().unwrap_or_default(),
            _ => noise.pick(&odd).cloned().unwrap_or_default(),
        }
    }

    /// Changes a document at one place.
    fn change(&self, value: &mut Value, noise: &mut Noise) {
        match value {
            Value::Object(map) => {
                let keys: Vec<String> = map.keys().cloned().collect();
                let key = noise.pick(&keys).cloned();
                match (noise.below(8), key) {
                    // A key that stood elsewhere, with a value that it had.
                    (0, _) | (_, None) => {
                        if let Some(key) = noise.pick(&self.keys)
                            && let Some(value) = self.values.get(key).and_then(|v| noise.pick(v))
                        {
                            map.insert(key.clone(), value.clone());
                        }
                    }
                    (1, Some(key)) => {
                        map.remove(&key);
                    }
                    (2, Some(key)) => {
                        let value = match self.values.get(&key).and_then(|v| noise.pick(v)) {
                            Some(value) if noise.below(4) > 0 => value.clone(),
                            _ => self.value(noise),
                        };
                        map.insert(key, value);
                    }
                    (_, Some(key)) => {
                        if let Some(value) = map.get_mut(&key) {
                            self.change(value, noise);
                        }
                    }
                }
            }
            Value::Array(list) => {
                let at = noise.below(list.len());
                match noise.below(8) {
                    0 => list.insert(at, self.value(noise)),
                    1 if !list.is_empty() => {
                        list.remove(at);
                    }
                    2 if !list.is_empty() => {
                        let copy = list[at].clone();
                        let count = [1, 2, 30][noise.below(3)];
                        list.extend(std::iter::repeat_n(copy, count));
                    }
                    3 if !list.is_empty() => {
                        let other = noise.below(list.len());
                        list.swap(at, other);
                    }
                    _ => match list.get_mut(at) {
                        Some(value) => self.change(value, noise),
                        None => list.push(self.value(noise)),
                    },
                }
            }
            Value::String(text) if noise.below(2) == 0 && !text.is_empty() => {
                let mut data = std::mem::take(text).into_bytes();
                self.garble(&mut data, noise);
                *text = String::from_utf8_lossy(&data).into_owned();
            }
            Value::Number(n) if noise.below(2) == 0 => {
                let n = n.as_f64().unwrap_or(0.0);
                let by = [0.5, 2.0, -1.0, 1000.0, 1.001, 0.001][noise.below(6)];
                *value = json!(n * by);
            }
            other => *other = self.value(noise),
        }
    }

    /// Changes bytes at one place.
    fn garble(&self, data: &mut Vec<u8>, noise: &mut Noise) {
        let at = noise.below(data.len() + 1);
        let len = [1, 2, 4, 16, 200][noise.below(5)].min(data.len() - at);
        let len = noise.below(len + 1);
        let number = |noise: &mut Noise| {
            [0_u32, 1, 0x7f, 0xff, 0x7fff, 0xffff, 0x7fff_ffff, u32::MAX][noise.below(8)]
        };
        match noise.below(10) {
            0 => {
                if let Some(b) = data.get_mut(at) {
                    *b ^= 1 << noise.below(8);
                }
            }
            1 => {
                if let Some(b) = data.get_mut(at) {
                    *b = noise.below(256) as u8;
                }
            }
            2 => {
                let size = [1, 2, 4][noise.below(3)];
                let bytes = number(noise).to_be_bytes();
                if let Some(room) = data.get_mut(at..at + size) {
                    room.copy_from_slice(&bytes[4 - size..]);
                }
            }
            3 => {
                data.drain(at..at + len);
            }
            4 => {
                let copy = data[at..at + len].to_vec();
                let to = noise.below(data.len() + 1);
                let count = [1, 1, 1, 40][noise.below(4)];
                data.splice(to..to, copy.repeat(count));
            }
            5 | 6 => {
                if let Some(word) = noise.pick(&self.words) {
                    data.splice(at..at + len, word.iter().copied());
                }
            }
            // Another number where one stands.
            7 | 8 => {
                let is_digit = |b: &u8| b.is_ascii_digit();
                let Some(from) = data[at..].iter().position(is_digit).map(|i| at + i) else {
                    return;
                };
                let len = data[from..].iter().take_while(|b| is_digit(b)).count();
                let new = match noise.below(3) {
                    0 => format!("-{}", noise.below(100)),
                    1 => number(noise).to_string(),
                    _ => noise.below(1000).to_string(),
                };
                data.splice(from..from + len, new.into_bytes());
            }
            _ => {
                let other = noise.pick(&self.all).map_or(&[][..], Vec::as_slice);
                let from = noise.below(other.len() + 1);
                let to = from + noise.below((other.len() - from).min(2000) + 1);
                data.splice(at..at + len, other[from..to].iter().copied());
            }
        }
    }

    /// Something new, made from what was seen.
    fn next(&self, kind: &str, noise: &mut Noise) -> Vec<u8> {
        let mut data = noise.pick(&self.all).cloned().unwrap_or_default();
        let times = 1 << noise.below(4);
        if is_json(kind) && noise.below(20) > 0 {
            let mut parts: Vec<Vec<u8>> = data.split(|b| *b == 0).map(<[u8]>::to_vec).collect();
            let at = noise.below(parts.len());
            if let Ok(mut value) = serde_json::from_slice(&parts[at]) {
                for _ in 0..times {
                    self.change(&mut value, noise);
                }
                parts[at] = value.to_string().into_bytes();
                return parts.join(&0);
            }
        }
        for _ in 0..times {
            self.garble(&mut data, noise);
        }
        data
    }
}

fn is_json(kind: &str) -> bool {
    matches!(kind, "document" | "template")
}

// ------------------------------------------------------------- the long look

/// What came of a run.
enum End {
    Fine(Vec<u64>),
    /// What happened.
    Bad(String),
}

/// Runs some files in a program of their own.
fn start(kind: &str, files: &[PathBuf], folder: &Path) -> End {
    let counts = folder.join("counts.profraw");
    let _ = std::fs::remove_file(&counts);
    let said = folder.join("said.txt");
    let open = |path: &Path| std::fs::File::create(path).expect("a file to write to");
    let program = std::env::current_exe().expect("the name of this program");
    let mut child = Command::new(program)
        .args(["run", kind])
        .args(files)
        .env("LLVM_PROFILE_FILE", &counts)
        .stdout(open(&folder.join("at.txt")))
        .stderr(open(&said))
        .stdin(Stdio::null())
        .spawn()
        .expect("a program that starts");
    let at = || {
        let text = std::fs::read_to_string(folder.join("at.txt")).unwrap_or_default();
        text.lines()
            .last()
            .and_then(|l| l.parse().ok())
            .unwrap_or(0_usize)
    };
    let (mut now, mut since, mut looked) = (0, Instant::now(), Instant::now());
    let (mut wait, mut stopped) = (Duration::from_millis(2), None);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the program goes on") {
            break status;
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_millis(20));
        if looked.elapsed() < Duration::from_millis(500) {
            continue;
        }
        looked = Instant::now();
        if at() != now {
            (now, since) = (at(), Instant::now());
        }
        let used = Command::new("ps")
            .args(["-o", "rss=", "-p", &child.id().to_string()])
            .output();
        let used = used.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
        let used: u64 = used.ok().and_then(|u| u.parse().ok()).unwrap_or(0);
        if since.elapsed() > LONG || used > MUCH {
            stopped = Some(format!("{:?}, {used} KiB", since.elapsed()));
            let _ = child.kill();
        }
    };
    if status.success() {
        return End::Fine(counted(&std::fs::read(&counts).unwrap_or_default()).unwrap_or_default());
    }
    let said = std::fs::read(said).unwrap_or_default();
    let said: String = String::from_utf8_lossy(&said).chars().take(1500).collect();
    End::Bad(stopped.unwrap_or_else(|| format!("{status}: {said}")))
}

/// Reads how often each place in the program was reached. The file begins with
/// its sizes, then come the functions, then the counts.
fn counted(file: &[u8]) -> Option<Vec<u64>> {
    let number = |i: usize| {
        let bytes = file.get(8 * i..8 * i + 8)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?) as usize)
    };
    const MAGIC: usize = 0xff6c_7072_6f66_7281;
    (number(0)? == MAGIC && number(1)? & 0xff == 11).then_some(())?;
    let (ids, functions, gap, count) = (number(2)?, number(3)?, number(4)?, number(5)?);
    let from = 19 * 8 + ids + functions * 72 + gap;
    let all = file.get(from..from + 8 * count)?;
    let (all, _) = all.as_chunks();
    Some(all.iter().map(|b| u64::from_le_bytes(*b)).collect())
}

/// Whether something is new in the counts: a place, or one that was reached
/// much more often than before.
fn is_new(best: &mut Vec<u8>, counts: &[u64], is_one: bool) -> bool {
    best.resize(best.len().max(counts.len()), 0);
    let mut found = false;
    for (best, count) in best.iter_mut().zip(counts) {
        let size = (64 - count.leading_zeros()).div_ceil(2) as u8;
        // Several at once say only which places are new.
        if size > *best && (is_one || *best == 0) {
            found = true;
            if is_one {
                *best = size;
            }
        }
    }
    found
}

fn look(folder: &Path, time: Duration) {
    let found = folder.join("found");
    std::fs::create_dir_all(&found).expect("a folder");
    let wanted = std::env::var("FUZZ_KINDS").unwrap_or_default();
    let kinds = KINDS
        .iter()
        .filter(|k| wanted.is_empty() || wanted.split(',').any(|w| w == **k));
    let kinds: Vec<&str> = kinds.copied().collect();
    let began = Instant::now();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let mut noise = Noise(now.map_or(1, |n| n.as_nanos() as u64) | 1);
    let (mut best, mut tried, mut bad) = (Vec::new(), 0_usize, 0_usize);
    let mut complaints: HashSet<String> = HashSet::new();
    let mut seen: BTreeMap<&str, Seen> = BTreeMap::new();
    let mut keep = |kind: &str, end: &End, data: &[u8]| {
        let End::Bad(what) = end else { return };
        // One of each is enough: the line that says where it happened.
        let place = what
            .lines()
            .find(|l| l.contains("panicked at"))
            .unwrap_or(what);
        // Why a PDF cannot be signed or something takes long is not said, so
        // that some of them are kept.
        let is_plain = !what.contains("panicked at");
        let is_new = (0..if is_plain { 12 } else { 1 }).any(|i| {
            complaints.insert(format!(
                "{kind} {i} {}",
                place.replace(char::is_numeric, "")
            ))
        });
        if is_new {
            let name = loop {
                bad += 1;
                let name = format!("{kind}-{bad}");
                if !found.join(&name).exists() {
                    break name;
                }
            };
            let _ = std::fs::write(found.join(&name), data);
            let _ = std::fs::write(found.join(format!("{name}.txt")), what);
            println!(
                "FOUND {name}: {}",
                what.lines().take(3).collect::<Vec<_>>().join(" ")
            );
        }
    };
    for kind in &kinds {
        let mut own = Seen::default();
        let files = std::fs::read_dir(folder.join("seen").join(kind));
        let mut files: Vec<PathBuf> = files
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.path())
            .collect();
        files.sort();
        for file in files {
            let data = std::fs::read(&file).unwrap_or_default();
            match start(kind, std::slice::from_ref(&file), folder) {
                End::Fine(counts) => {
                    is_new(&mut best, &counts, true);
                    own.add(kind, data);
                }
                bad => keep(kind, &bad, &data),
            }
        }
        println!(
            "{kind}: {} to begin with, {} places",
            own.all.len(),
            places(&best)
        );
        if !own.all.is_empty() {
            seen.insert(kind, own);
        }
    }
    let mut told = Instant::now();
    while began.elapsed() < time {
        for (kind, seen) in &mut seen {
            let batch: Vec<Vec<u8>> = (0..BATCH).map(|_| seen.next(kind, &mut noise)).collect();
            let files: Vec<PathBuf> = (0..BATCH)
                .map(|i| folder.join(format!("try-{i}")))
                .collect();
            for (file, data) in files.iter().zip(&batch) {
                std::fs::write(file, data).expect("a file to write to");
            }
            tried += BATCH;
            let end = start(kind, &files, folder);
            let is_odd = match &end {
                End::Fine(counts) => is_new(&mut best, counts, false),
                End::Bad(..) => true,
            };
            let is_bad = matches!(end, End::Bad(..));
            let mut is_found = false;
            if !is_odd {
                continue;
            }
            for (file, data) in files.iter().zip(&batch) {
                match start(kind, std::slice::from_ref(file), folder) {
                    End::Fine(counts) if is_new(&mut best, &counts, true) => {
                        let own = folder.join("seen").join(kind);
                        let mut names = (seen.all.len()..).map(|n| format!("new-{n:05}"));
                        let name = names.find(|n| !own.join(n).exists());
                        let place = own.join(name.expect("a free name"));
                        // Long ones make everything slow.
                        if data.len() < 300_000 {
                            let _ = std::fs::write(place, data);
                            seen.add(kind, data.clone());
                        }
                    }
                    End::Fine(_) => {}
                    bad => {
                        is_found = true;
                        keep(kind, &bad, data);
                    }
                }
            }
            if is_bad && !is_found {
                // Only all of them one after another do it.
                println!("{kind}: a whole batch fails, but none of it alone");
                let name = format!("batch-{kind}-{tried}");
                let _ = std::fs::create_dir_all(found.join(&name));
                for (i, data) in batch.iter().enumerate() {
                    let _ = std::fs::write(found.join(&name).join(i.to_string()), data);
                }
            }
        }
        if told.elapsed() > Duration::from_secs(60) {
            told = Instant::now();
            let kept: Vec<String> = seen
                .iter()
                .map(|(k, s)| format!("{k} {}", s.all.len()))
                .collect();
            println!(
                "{} min: {tried} tried, {} places, {}",
                began.elapsed().as_secs() / 60,
                places(&best),
                kept.join(", ")
            );
        }
    }
    println!("{tried} tried, {} places reached", places(&best));
}

fn places(best: &[u8]) -> usize {
    best.iter().filter(|n| **n > 0).count()
}

// --------------------------------------------------------- what to begin with

/// Puts what the repository has into the folder.
fn seed(folder: &Path) {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let mut count = 0;
    let mut put = |kind: &str, data: &[u8]| {
        let place = folder.join("seen").join(kind);
        std::fs::create_dir_all(&place).expect("a folder");
        std::fs::write(place.join(format!("{count:03}")), data).expect("a file");
        count += 1;
    };
    let mut documents: Vec<String> = Vec::new();
    for name in ["FORMAT", "CORE", "TEMPLATES"] {
        let text = std::fs::read_to_string(root.join(format!("docs/{name}.md"))).expect("docs");
        let blocks = text.split("```json\n").skip(1);
        documents.extend(blocks.filter_map(|b| Some(b.split("```").next()?.to_owned())));
    }
    documents.extend(medu::topics().into_iter().filter_map(medu::example));
    for name in [
        "contract",
        "e-invoice",
        "formulas",
        "invoice",
        "report",
        "codes",
    ] {
        let file = root.join(format!("examples/{name}.json"));
        documents.extend(std::fs::read_to_string(file));
    }
    let (fonts, limits) = (FontBook::new(), Limits::default());
    for text in &documents {
        let kind = if text.contains("{{") {
            "template"
        } else {
            "document"
        };
        put(kind, text.as_bytes());
        if let Ok(made) = medu::render_pdf(text, &fonts, &limits) {
            put("signed", &made.pdf);
            if made.pdf.len() < 60_000 {
                put("page", &made.pdf);
            }
        }
    }
    let read = |name: &str| std::fs::read(root.join(name)).expect("a file");
    let template = read("examples/invoice-template.json");
    put(
        "template",
        &[&template[..], b"\0", &read("examples/invoice-data.json")].concat(),
    );
    for name in ["drawing.svg", "filters.svg"] {
        put("drawing", &read(&format!("crates/medu/tests/data/{name}")));
    }
    put("picture", &read("crates/medu/tests/data/logo.png"));
    for name in [
        "LibertinusSerif-Regular.otf",
        "DejaVuSansMono.ttf",
        "NewCMMath-Regular.otf",
    ] {
        put("font", &read(&format!("crates/medu/fonts/{name}")));
    }
    put("literature", &read("examples/literature.bib"));
    put("literature", &read("examples/literature.json"));
    put("table", b"name;price\n\"a;b\";1,5\n\xc3\xa4;2\n");
    put("table", b"a,b\r\n1,\"x\"\"y\"\r\n");
    put("time", &answer());
    println!("{count} files");
}

/// Looks at a signed file, or at a good one with a list or an answer.
fn checks(kind: &str, data: &[u8]) -> Result<(), String> {
    let mut trust = Trust::new();
    let folder = std::env::var("FUZZ_TRUST").unwrap_or_default();
    let read = |name: &str| std::fs::read(Path::new(&folder).join(name)).unwrap_or_default();
    let _ = trust.add_anchors(&read("trust.pem"));
    let good = if kind == "list" {
        if trust.add_list(data).is_err() && trust.add_answer(data).is_err() {
            return Ok(());
        }
        read("good.pdf")
    } else {
        data.to_vec()
    };
    let _ = verify(&good, &trust, "2026-12-20T12:00:00Z");
    Ok(())
}

/// The answer of a time service (RFC 3161). The place of the sum is marked.
fn answer() -> Vec<u8> {
    let der = |kind: u8, parts: &[&[u8]]| {
        let inner = parts.concat();
        let len = (inner.len() as u16).to_be_bytes();
        [&[kind, 0x82][..], &len, &inner].concat()
    };
    let all = |parts: &[&[u8]]| der(0x30, parts);
    let kind = all(&[b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01"]);
    let sum = all(&[&kind, &der(0x04, &[MARK])]);
    let time = der(0x18, &[b"20260131120000.5Z"]);
    let info = all(&[b"\x02\x01\x01\x06\x01\x2a", &sum, b"\x02\x01\x07", &time]);
    let content = all(&[
        b"\x06\x0b\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x04",
        &der(0xa0, &[&der(0x04, &[&info])]),
    ]);
    let data = all(&[b"\x02\x01\x03", &der(0x31, &[]), &content]);
    let token = all(&[
        b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02",
        &der(0xa0, &[&data]),
    ]);
    all(&[&all(&[&[2, 1, 0]]), &token])
}
