//! The `medu` command: `render`, `check`, `expand`, `invoice`, `schema` and `fonts`.

use std::io::{Read, Write};
use std::process::ExitCode;

const USAGE: &str = "\
medu - typeset documents from JSON

Usage:
  medu render <input.json> -o <output.pdf> [--data <data.json>] [--csv <name>=<table.csv>]...
              [--decimal <. or ,>] [--csv-text <name>.<column>]... [--file [name=]<file>]... [--font <file>]... [--json]
  medu check  <input.json> [--data <data.json>] [--csv <name>=<table.csv>]... [--file [name=]<file>]... [--json]
  medu expand <input.json> [--data <data.json>] [--csv <name>=<table.csv>]...
  medu invoice <input.json> -o <invoice.xml> [--data <data.json>] [--csv <name>=<table.csv>]...
  medu schema
  medu fonts  [--font <file>]...

<input.json> may be - to read standard input; -o - writes to standard output.
--data fills the values of a JSON file into the placeholders of a template.
--csv hands over a table as a list under a name; its first line names the columns.
--decimal says whether numbers in these tables have a point or a comma before their
decimal places; without it, a column that could be read in two ways is an error.
--csv-text <name>.<column> keeps a column as it is written, such as article numbers.
expand prints the document with its data filled in, without setting it.
invoice writes only the XML of an electronic invoice that the document has as data.
--file hands over a picture or attachment the document may name, under its file
name or under the name in front of \"=\". Medu reads no other files and never uses the network.
--font adds a font file (TTF, OTF, TTC); it may be given several times.
--json prints problems as JSON for programs that correct their own documents.

Exit status: 0 success, 1 the document has problems, 2 wrong usage or a file error.";

/// The largest file read, whatever it is.
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

fn read_input(path: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    if path == "-" {
        std::io::stdin()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("cannot read standard input: {e}"))?;
    } else {
        let file = std::fs::File::open(path).map_err(|e| format!("cannot open {path}: {e}"))?;
        file.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("cannot read {path}: {e}"))?;
    }
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("{path} is larger than {MAX_FILE_BYTES} bytes"));
    }
    Ok(buf)
}

struct Args {
    command: String,
    input: Option<String>,
    output: Option<String>,
    fonts: Vec<String>,
    data: Option<String>,
    tables: Vec<String>,
    decimal: Option<char>,
    texts: Vec<String>,
    files: Vec<String>,
    json: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or("no command given")?;
    let mut out = Args {
        command,
        input: None,
        output: None,
        fonts: Vec::new(),
        data: None,
        tables: Vec::new(),
        decimal: None,
        texts: Vec::new(),
        files: Vec::new(),
        json: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => out.output = Some(args.next().ok_or("-o needs a file name")?),
            "--font" => out
                .fonts
                .push(args.next().ok_or("--font needs a file name")?),
            "--data" => out.data = Some(args.next().ok_or("--data needs a file name")?),
            "--csv" => out
                .tables
                .push(args.next().ok_or("--csv needs a name and a file")?),
            "--decimal" => {
                out.decimal = match args.next().as_deref() {
                    Some(".") => Some('.'),
                    Some(",") => Some(','),
                    _ => return Err("--decimal is followed by . or ,".into()),
                }
            }
            "--csv-text" => out
                .texts
                .push(args.next().ok_or("--csv-text needs a table and a column")?),
            "--file" => out
                .files
                .push(args.next().ok_or("--file needs a file name")?),
            "--json" => out.json = true,
            "-" => out.input = Some(arg),
            a if a.starts_with('-') => return Err(format!("unknown option {a}")),
            _ if out.input.is_none() => out.input = Some(arg),
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    Ok(out)
}

fn load_fonts(paths: &[String]) -> Result<medu::FontBook, String> {
    let mut book = medu::FontBook::new();
    for path in paths {
        let data = read_input(path)?;
        if book.add(data) == 0 {
            return Err(format!("{path} is not a usable font file"));
        }
    }
    Ok(book)
}

/// Reads the files a document may name. `logo=path/to/file.png` gives the
/// name; a bare path is known by its file name.
fn load_files(specs: &[String]) -> Result<medu::Files, String> {
    let mut files = medu::Files::new();
    for spec in specs {
        let (name, path) = match spec.split_once('=') {
            Some((name, path)) if !name.is_empty() => (name.to_owned(), path),
            _ => {
                let name = std::path::Path::new(spec)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| format!("{spec} has no file name"))?;
                (name.to_owned(), spec.as_str())
            }
        };
        let data = read_input(path)?;
        if !files.insert(name, data) {
            return Err(format!("{path} is too large, or there are too many files"));
        }
    }
    Ok(files)
}

/// Adds tables to the data, each as a list under its name.
fn load_tables(
    args: &Args,
    data: Option<serde_json::Value>,
) -> Result<Option<serde_json::Value>, String> {
    let mut texts: Vec<(&str, &str)> = Vec::new();
    for text in &args.texts {
        let (table, column) = text
            .split_once('.')
            .ok_or_else(|| format!("--csv-text {text} should be written as name.column"))?;
        if !args
            .tables
            .iter()
            .any(|t| t.split_once('=').is_some_and(|(n, _)| n == table))
        {
            return Err(format!(
                "--csv-text names the table {table}, but no --csv does"
            ));
        }
        texts.push((table, column));
    }
    if args.tables.is_empty() {
        return Ok(data);
    }
    let mut data = data.unwrap_or_else(|| serde_json::json!({}));
    let Some(map) = data.as_object_mut() else {
        return Err("the data is not an object, so no table can be added to it".into());
    };
    for table in &args.tables {
        let (name, path) = table
            .split_once('=')
            .filter(|(name, path)| !name.is_empty() && !path.is_empty())
            .ok_or_else(|| format!("--csv {table} should be written as name=file.csv"))?;
        let options = medu::csv::CsvOptions {
            decimal: args.decimal,
            delimiter: None,
            texts: texts
                .iter()
                .filter(|(table, _)| *table == name)
                .map(|(_, column)| (*column).to_owned())
                .collect(),
        };
        let rows =
            medu::csv::read(&read_input(path)?, options).map_err(|e| format!("{path}: {e}"))?;
        map.insert(name.to_owned(), rows);
    }
    Ok(Some(data))
}

fn write_output(output: &str, bytes: &[u8]) -> Result<(), String> {
    if output == "-" {
        std::io::stdout()
            .write_all(bytes)
            .map_err(|e| format!("cannot write standard output: {e}"))
    } else {
        std::fs::write(output, bytes).map_err(|e| format!("cannot write {output}: {e}"))
    }
}

fn report(err: &medu::Error, json: bool) {
    if json {
        println!("{}", err.to_json());
    } else {
        eprintln!("{err}");
    }
}

fn run() -> Result<ExitCode, String> {
    let args = parse_args()?;
    match args.command.as_str() {
        "schema" => {
            let text = serde_json::to_string_pretty(&medu::schema()).map_err(|e| e.to_string())?;
            println!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        "fonts" => {
            let book = load_fonts(&args.fonts)?;
            for family in book.families() {
                println!("{family}");
            }
            Ok(ExitCode::SUCCESS)
        }
        "check" | "render" | "expand" | "invoice" => {
            let input = args.input.as_deref().ok_or("no input file given")?;
            let bytes = read_input(input)?;
            let text =
                String::from_utf8(bytes).map_err(|_| format!("{input} is not UTF-8 text"))?;
            let limits = medu::Limits::default();
            let data: Option<serde_json::Value> = match args.data.as_deref() {
                None => None,
                Some(path) => {
                    let bytes = read_input(path)?;
                    Some(
                        serde_json::from_slice(&bytes)
                            .map_err(|e| format!("{path} is not valid JSON: {e}"))?,
                    )
                }
            };
            let data = load_tables(&args, data)?;
            if args.command == "expand" {
                return Ok(match medu::expand(&text, data.as_ref(), &limits) {
                    Ok(filled) => {
                        let text =
                            serde_json::to_string_pretty(&filled).map_err(|e| e.to_string())?;
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        report(&e, args.json);
                        ExitCode::from(1)
                    }
                });
            }
            if args.command == "check" {
                let files = load_files(&args.files)?;
                return Ok(match medu::parse_with_data(&text, data.as_ref(), &limits) {
                    Ok(doc) => {
                        let warnings = medu::check_literature(&doc, &files, &limits);
                        if args.json {
                            println!(
                                "{}",
                                serde_json::json!({ "ok": true, "warnings": warnings })
                            );
                        } else {
                            for w in &warnings {
                                eprintln!("warning: {w}");
                            }
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        report(&e, args.json);
                        ExitCode::from(1)
                    }
                });
            }
            let output = args
                .output
                .as_deref()
                .ok_or_else(|| format!("{} needs -o <output>", args.command))?;
            if args.command == "invoice" {
                let doc = match medu::parse_with_data(&text, data.as_ref(), &limits) {
                    Ok(doc) => doc,
                    Err(e) => {
                        report(&e, args.json);
                        return Ok(ExitCode::from(1));
                    }
                };
                let Some(medu::invoice::EInvoice::Data(invoice)) = &doc.pdf.e_invoice else {
                    return Err("the document has no invoice as data in pdf.e_invoice".into());
                };
                let xml = invoice
                    .xml(doc.info.date.as_deref())
                    .map_err(|e| e.to_string())?;
                write_output(output, xml.as_bytes())?;
                return Ok(ExitCode::SUCCESS);
            }
            let fonts = load_fonts(&args.fonts)?;
            let files = load_files(&args.files)?;
            let input = medu::Input {
                json: &text,
                data: data.as_ref(),
                fonts: &fonts,
                files: &files,
                limits: &limits,
            };
            match medu::render(&input) {
                Ok(out) => {
                    write_output(output, &out.pdf)?;
                    if args.json && output != "-" {
                        println!(
                            "{}",
                            serde_json::json!({ "ok": true, "pages": out.pages, "warnings": out.warnings })
                        );
                    } else {
                        for w in &out.warnings {
                            eprintln!("warning: {w}");
                        }
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(e) => {
                    report(&e, args.json);
                    Ok(ExitCode::from(1))
                }
            }
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command {other}")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("medu: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
