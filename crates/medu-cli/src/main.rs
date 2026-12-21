//! The `medu` command: `render`, `check`, `expand`, `invoice`, `sign`,
//! `template`, `schema` and `fonts`.

use std::io::{Read, Write};
use std::process::ExitCode;

const USAGE: &str = "\
medu - typeset documents from JSON

Usage:
  medu render <input.json> -o <output.pdf, .svg, .png or .html> [--theme <theme.json>] [--data <data.json>]... [--csv <name>=<table.csv>]...
              [--separator <sign or tab>] [--decimal <. or ,>] [--csv-text <name>.<column>]... [--file [name=]<file>]... [--font <file>]... [--json]
              [--format <pdf, svg, png or html>] [--pages <1,3-5>] [--ppi <number>] [--transparent]
  medu check  <input.json> [--theme <theme.json>] [--data <data.json>]... [--csv <name>=<table.csv>]... [--font <file>]... [--file [name=]<file>]... [--json]
  medu expand <input.json> [--theme <theme.json>] [--data <data.json>]... [--csv <name>=<table.csv>]...
  medu invoice <input.json> -o <invoice.xml> [--theme <theme.json>] [--data <data.json>]... [--csv <name>=<table.csv>]...
  medu sign <input.pdf> -o <output.pdf> --key <key.pem> --certificates <chain.pem> [--field <name>]
              [--reason <text>] [--location <text>] [--contact <text>] [--date <2026-01-31T12:00:00Z>]
              [--look <look.json or picture>] [--file [name=]<file>]... [--time-request <question.tsq>] [--password-file <file>] [--owner-password-file <file>]
  medu timestamp <signed.pdf> -o <output.pdf> --answer <answer.tsr>
  medu verify <signed.pdf> [--trust <roots.pem>]... [--certificates <more.pem>] [--crl <list.crl>]... [--ocsp <answer.der>]...
              [--date <2026-01-31T12:00:00Z>] [--json] [--version <number> -o <as-signed.pdf>]
  medu template [<name>] [--lang <de or en>] [-o <output.json>]
  medu schema [<element or part>]
  medu example [<element or part>]
  medu fonts  [--font <file>]...

<input.json> may be - to read standard input; -o - writes to standard output.
The ending of the output names its format; --format says it where there is none.
SVG and PNG have one file for each page: {p} in the name stands for the number of the
page, {0p} for the same with zeros in front, {t} for the number of all pages. Without
them, several pages become name-1.png, name-2.png and so on.
--pages chooses pages, --ppi the pixels per inch of a PNG (144 if not given), and
--transparent leaves out the white ground. All three are for SVG and PNG.
schema prints the JSON Schema of the format. All of it is long; with a name, such as
table or page, it is that of one element or part. example prints a short document
with it, and without a name lists what there is.
template lists the ready-made documents, or prints one to start from.
--theme puts a file with the fonts, styles and page of a house under the document;
what the document says itself wins.
--data fills the values of a JSON file into the placeholders of a template; of several
files the later ones win.
--csv hands over a table as a list under a name; its first line names the columns.
--separator says what stands between the cells of these tables; without it, the sign
that fits all lines is found, and a table that fits two of them is an error.
--decimal says whether numbers in these tables have a point or a comma before their
decimal places; without it, a column that could be read in two ways is an error.
--csv-text <name>.<column> keeps a column as it is written, such as article numbers.
expand prints the document with its data filled in, without setting it.
invoice writes only the XML of an electronic invoice that the document has as data.
sign puts a digital signature behind a PDF that medu wrote, in the signature field with
the name given, in the first one that is free, or without a field if there is none. The
key and the certificates, that of the signer first, are PEM files. --look is what the field
then shows: a picture, or a document of Medu that gets the size of the field and may name
{{signer}}, {{date}}, {{reason}}, {{location}} and {{contact}}. --date is now if not given. With --time-request
it also writes a question for a time service (RFC 3161); timestamp puts the answer that
you fetched from one into the signature. With --password-file or --owner-password-file the
signed file is encrypted as well, with the password in that file.
verify looks at the signatures of any PDF: whether what they cover is as it was signed,
who signed it, and whether that can be trusted. Whom to trust you say with --trust: the
certificates of offices you know, or of persons, as PEM or DER. --crl and --ocsp hand over
the lists and answers of offices about certificates that were withdrawn, which you fetched;
with one of them, this has to be known for each certificate. --date is the time to look from,
now if not given. --version writes the file as it was when that signature was made, so that
you can look at it. The status is 0 only if all signatures are good and cover the whole file.
--file hands over a picture or attachment the document may name, under its file
name or under the name in front of \"=\". Medu reads no other files and never uses the network.
--font adds a font file (TTF, OTF, TTC); it may be given several times.
--json prints problems as JSON for programs that correct their own documents.

Exit status: 0 success, 1 the document has problems, 2 wrong usage or a file error.";

/// The largest file read, whatever it is.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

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
    data: Vec<String>,
    theme: Option<String>,
    lang: Option<String>,
    tables: Vec<String>,
    decimal: Option<char>,
    separator: Option<char>,
    texts: Vec<String>,
    files: Vec<String>,
    json: bool,
    format: Option<Format>,
    pages: Vec<(usize, usize)>,
    ppi: Option<f64>,
    transparent: bool,
    key: Option<String>,
    certificates: Option<String>,
    signing: medu::sign::Signing,
    time_request: Option<String>,
    look: Option<String>,
    trust: Vec<String>,
    lists: Vec<String>,
    answers: Vec<String>,
    version: Option<usize>,
    answer: Option<String>,
    password: Option<String>,
    owner_password: Option<String>,
}

/// What a document is written as.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    Pdf,
    Svg,
    Png,
    Html,
}

impl Format {
    fn named(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "pdf" => Some(Self::Pdf),
            "svg" => Some(Self::Svg),
            "png" => Some(Self::Png),
            "html" | "htm" => Some(Self::Html),
            _ => None,
        }
    }

    /// The format of an output: what was asked for, or what its ending says.
    /// Without an ending it is PDF.
    fn of(args: &Args, output: &str) -> Result<Self, String> {
        if let Some(format) = args.format {
            return Ok(format);
        }
        let ending = std::path::Path::new(output).extension();
        match ending.map(|e| e.to_string_lossy()) {
            None => Ok(Self::Pdf),
            Some(e) => Self::named(&e).ok_or_else(|| {
                format!(
                    "{output} ends with none of .pdf, .svg, .png and .html; say with --format what it is"
                )
            }),
        }
    }
}

/// Reads page numbers such as `1,3-5,8-`.
fn parse_pages(text: &str) -> Result<Vec<(usize, usize)>, String> {
    let bad = || format!("--pages {text} is not a list such as 1,3-5 or 8-");
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<usize>().ok())
            .flatten()
            .filter(|n| *n > 0)
            .ok_or_else(bad)
    };
    text.split(',')
        .map(|part| {
            let part = part.trim();
            let (from, to) = match part.split_once('-') {
                None => (number(part)?, number(part)?),
                Some((from, "")) => (number(from)?, usize::MAX),
                Some(("", to)) => (1, number(to)?),
                Some((from, to)) => (number(from)?, number(to)?),
            };
            if from > to {
                Err(bad())
            } else {
                Ok((from, to))
            }
        })
        .collect()
}

/// The name of the file for a page.
fn page_name(output: &str, number: usize, count: usize, several: bool) -> String {
    let width = count.to_string().len();
    if ["{p}", "{0p}"].iter().any(|p| output.contains(p)) {
        return output
            .replace("{p}", &number.to_string())
            .replace("{0p}", &format!("{number:0width$}"))
            .replace("{t}", &count.to_string());
    }
    let output = output.replace("{t}", &count.to_string());
    if !several {
        return output;
    }
    let folder = output.rfind(['/', '\\']).map_or(0, |i| i + 1);
    match output.rfind('.').filter(|i| *i > folder) {
        Some(dot) => format!("{}-{number}{}", &output[..dot], &output[dot..]),
        None => format!("{output}-{number}"),
    }
}

/// What time it is, as 2026-01-31T12:00:00Z.
fn now() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    time_of(seconds)
}

fn time_of(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let (mut year, mut day) = (1970, days);
    while day >= 365 + u64::from(leap(year)) {
        day -= 365 + u64::from(leap(year));
        year += 1;
    }
    let lengths = [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0;
    while day >= lengths[month] {
        day -= lengths[month];
        month += 1;
    }
    format!(
        "{year:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        month + 1,
        day + 1,
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn parse_args() -> Result<Args, String> {
    // A name that is no UTF-8 is refused here; std::env::args would stop
    // the program instead.
    let given: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| {
            a.into_string()
                .map_err(|a| format!("{} is not UTF-8 text", shown(&a.to_string_lossy())))
        })
        .collect::<Result<_, _>>()?;
    let mut args = given.into_iter();
    let command = args.next().ok_or("no command given")?;
    let mut out = Args {
        command,
        input: None,
        output: None,
        fonts: Vec::new(),
        data: Vec::new(),
        theme: None,
        lang: None,
        tables: Vec::new(),
        decimal: None,
        separator: None,
        texts: Vec::new(),
        files: Vec::new(),
        json: false,
        format: None,
        pages: Vec::new(),
        ppi: None,
        transparent: false,
        key: None,
        certificates: None,
        signing: medu::sign::Signing::default(),
        time_request: None,
        look: None,
        trust: Vec::new(),
        lists: Vec::new(),
        answers: Vec::new(),
        version: None,
        answer: None,
        password: None,
        owner_password: None,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => out.output = Some(args.next().ok_or("-o needs a file name")?),
            "--font" => out
                .fonts
                .push(args.next().ok_or("--font needs a file name")?),
            "--data" => out
                .data
                .push(args.next().ok_or("--data needs a file name")?),
            "--theme" => out.theme = Some(args.next().ok_or("--theme needs a file name")?),
            "--lang" => out.lang = Some(args.next().ok_or("--lang needs a language")?),
            "--csv" => out
                .tables
                .push(args.next().ok_or("--csv needs a name and a file")?),
            "--separator" => {
                let given = args.next().unwrap_or_default();
                let mut chars = given.chars();
                out.separator = match (given.as_str(), chars.next(), chars.next()) {
                    ("tab", ..) => Some('\t'),
                    (_, Some(c), None) => Some(c),
                    _ => {
                        return Err(
                            "--separator is followed by one sign, such as \";\", or by tab".into(),
                        );
                    }
                };
            }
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
            "--format" => {
                out.format = Some(
                    args.next()
                        .as_deref()
                        .and_then(Format::named)
                        .ok_or("--format is followed by pdf, svg, png or html")?,
                );
            }
            "--pages" => {
                out.pages = parse_pages(&args.next().ok_or("--pages needs page numbers")?)?;
            }
            "--ppi" => {
                out.ppi = Some(
                    args.next()
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && *v > 0.0)
                        .ok_or("--ppi needs a number above 0")?,
                );
            }
            "--transparent" => out.transparent = true,
            "--key" => out.key = Some(args.next().ok_or("--key needs a file name")?),
            "--certificates" => {
                out.certificates = Some(args.next().ok_or("--certificates needs a file name")?);
            }
            "--time-request" => {
                out.time_request = Some(args.next().ok_or("--time-request needs a file name")?);
            }
            "--trust" => out
                .trust
                .push(args.next().ok_or("--trust needs a file name")?),
            "--crl" => out
                .lists
                .push(args.next().ok_or("--crl needs a file name")?),
            "--ocsp" => out
                .answers
                .push(args.next().ok_or("--ocsp needs a file name")?),
            "--version" => {
                out.version = Some(
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .filter(|v| *v > 0)
                        .ok_or("--version needs the number of a signature")?,
                );
            }
            "--look" => out.look = Some(args.next().ok_or("--look needs a file name")?),
            "--answer" => out.answer = Some(args.next().ok_or("--answer needs a file name")?),
            "--password-file" => {
                out.password = Some(args.next().ok_or("--password-file needs a file name")?);
            }
            "--owner-password-file" => {
                let file = args
                    .next()
                    .ok_or("--owner-password-file needs a file name")?;
                out.owner_password = Some(file);
            }
            "--field" => out.signing.field = Some(args.next().ok_or("--field needs a name")?),
            "--reason" => out.signing.reason = Some(args.next().ok_or("--reason needs a text")?),
            "--location" => {
                out.signing.location = Some(args.next().ok_or("--location needs a text")?);
            }
            "--contact" => {
                out.signing.contact = Some(args.next().ok_or("--contact needs a text")?);
            }
            "--date" => out.signing.date = args.next().ok_or("--date needs a time")?,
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

fn read_json(path: &str) -> Result<serde_json::Value, String> {
    let bytes = read_input(path)?;
    // A mark of the byte order, which some editors write, is no content.
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(body).map_err(|e| format!("{path} is not valid JSON: {e}"))
}

/// Reads the data for a template. Files after the first add their values to
/// it, or replace those of the same name.
fn load_data(paths: &[String]) -> Result<Option<serde_json::Value>, String> {
    let mut all: Option<serde_json::Value> = None;
    for path in paths {
        let next = read_json(path)?;
        all = Some(match (all, next) {
            (None, next) => next,
            (Some(serde_json::Value::Object(mut all)), serde_json::Value::Object(next)) => {
                all.extend(next);
                serde_json::Value::Object(all)
            }
            _ => return Err("several --data files can only be joined if each is an object".into()),
        });
    }
    Ok(all)
}

/// Lists the ready-made documents, or writes one of them.
fn no_topic(name: &str) -> String {
    medu::unknown_topic(name)
}

fn template(args: &Args) -> Result<ExitCode, String> {
    use medu::templates;
    let Some(name) = args.input.as_deref() else {
        for t in templates::ALL {
            println!("{:<10} {}", t.name, t.about);
        }
        return Ok(ExitCode::SUCCESS);
    };
    let found = templates::get(name).ok_or_else(|| {
        let names: Vec<&str> = templates::ALL.iter().map(|t| t.name).collect();
        format!(
            "there is no template {name}; there are {}",
            names.join(", ")
        )
    })?;
    let lang = args.lang.as_deref().unwrap_or("en");
    let json = found
        .json(lang)
        .ok_or_else(|| format!("there are templates in de and en, not in {lang}"))?;
    write_output(args.output.as_deref().unwrap_or("-"), json.as_bytes())?;
    Ok(ExitCode::SUCCESS)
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
            delimiter: args.separator,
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

/// A signed file, written beside its place so that the one that stands there,
/// which may be the only copy, stays whole until all is there.
struct Waiting<'b> {
    name: String,
    bytes: &'b [u8],
    /// Where it waits, and where it goes to.
    beside: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

impl<'b> Waiting<'b> {
    fn new(output: &str, bytes: &'b [u8]) -> Result<Self, String> {
        use std::fs::{self, OpenOptions};
        let wrong = |e: std::io::Error| format!("cannot write {output}: {e}");
        let place = std::path::Path::new(output);
        let mut waiting = Self {
            name: output.to_owned(),
            bytes,
            beside: None,
        };
        // What stands for something that is open already cannot be replaced.
        if output == "-" || place.starts_with("/dev") {
            return Ok(waiting);
        }
        let to = match fs::metadata(place) {
            Ok(about) => {
                // It has to be one that may be written.
                OpenOptions::new().write(true).open(place).map_err(wrong)?;
                #[cfg(unix)]
                let is_alone = std::os::unix::fs::MetadataExt::nlink(&about) == 1;
                #[cfg(not(unix))]
                let is_alone = true;
                if !about.is_file() || !is_alone {
                    return Ok(waiting);
                }
                place.canonicalize().map_err(wrong)?
            }
            // A link to a file that is not there yet.
            Err(_) if place.is_symlink() => return Ok(waiting),
            Err(_) => place.to_owned(),
        };
        let name = to.file_name().unwrap_or_default().to_string_lossy();
        let short: String = name.chars().take(40).collect();
        let old = fs::metadata(&to).ok();
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if old.is_some() {
            // Nobody else reads it before it has the rights of the old one.
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        // Some may be left from a run that was stopped.
        let names = (0..100).map(|i| format!(".{short}.{}-{i}.part", std::process::id()));
        let mut beside = std::path::PathBuf::new();
        let mut file = Err(std::io::ErrorKind::AlreadyExists.into());
        for name in names {
            beside = to.with_file_name(name);
            file = options.open(&beside);
            let is_taken = |e: &std::io::Error| e.kind() == std::io::ErrorKind::AlreadyExists;
            if !file.as_ref().is_err_and(is_taken) {
                break;
            }
        }
        match file {
            Ok(mut file) => {
                let rights = old.map_or(Ok(()), |old| file.set_permissions(old.permissions()));
                let written = rights
                    .and_then(|()| file.write_all(bytes))
                    .and_then(|()| file.sync_all());
                if let Err(e) = written {
                    let _ = fs::remove_file(&beside);
                    return Err(wrong(e));
                }
                waiting.beside = Some((beside, to));
            }
            // Some folders take no new files, but let old ones be changed.
            Err(e) if !to.exists() => return Err(wrong(e)),
            Err(_) => {}
        }
        Ok(waiting)
    }

    fn finish(mut self) -> Result<(), String> {
        if self.name == "-" {
            return write_output("-", self.bytes);
        }
        if let Some((beside, to)) = self.beside.take() {
            if std::fs::rename(&beside, to).is_ok() {
                return Ok(());
            }
            // Some files may be changed, but not replaced.
            if std::fs::remove_file(&beside).is_err() {
                eprintln!(
                    "warning: {} is left over and can be deleted",
                    shown(&beside.to_string_lossy())
                );
            }
        }
        write_output(&self.name, self.bytes)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some((beside, _)) = &self.beside {
            let _ = std::fs::remove_file(beside);
        }
    }
}

/// Whether two names stand for one file, whatever links lead to it. Files that
/// are not there yet are told apart by their folders and names.
fn is_same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a == "-" || b == "-" {
        return false;
    }
    let place = |name: &str| {
        let mut path = std::path::PathBuf::from(name);
        // A link to a file that is not there yet: it is made by writing.
        for _ in 0..40 {
            if let Ok(whole) = path.canonicalize() {
                return Some(whole);
            }
            let Ok(to) = path.read_link() else { break };
            path = path.parent()?.join(to);
        }
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.unwrap_or(std::path::Path::new("."));
        Some(folder.canonicalize().ok()?.join(path.file_name()?))
    };
    // One file can also have several names.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let number = |name: &str| std::fs::metadata(name).ok().map(|m| (m.dev(), m.ino()));
        if number(a).is_some_and(|a| Some(a) == number(b)) {
            return true;
        }
    }
    // On many computers small and capital letters make no difference.
    let place = |name: &str| place(name).map(|p| p.to_string_lossy().to_lowercase());
    place(a).is_some_and(|a| Some(a) == place(b))
}

/// Refuses to write over a file that is needed.
fn keep(output: &str, what: &str, others: &[(&Option<String>, &str)]) -> Result<(), String> {
    for (other, name) in others {
        if other.as_ref().is_some_and(|o| is_same(o, output)) {
            return Err(format!("{what} needs another file than {name}"));
        }
    }
    Ok(())
}

/// Whether a sign could do something to a terminal: move, colour or hide text,
/// or turn its direction.
fn acts(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A message with names and texts of a document, safe to be shown.
fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if acts(c) && c != '\n' {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// The same for JSON, which says the same afterwards.
fn safe_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if acts(c) && c != '\n' {
            out.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

fn report(err: &medu::Error, json: bool) {
    if json {
        println!("{}", safe_json(&err.to_json().to_string()));
    } else {
        eprintln!("{}", shown(&err.to_string()));
    }
}

/// Writes each page as a file of its own.
fn render_pictures(
    args: &Args,
    input: &medu::Input,
    output: &str,
    format: Format,
) -> Result<ExitCode, String> {
    if args.ppi.is_some() && format == Format::Svg {
        return Err("--ppi is for PNG; SVG has no pixels".into());
    }
    let options = medu::PageOptions {
        format: if format == Format::Svg {
            medu::PageFormat::Svg
        } else {
            medu::PageFormat::Png {
                ppi: args.ppi.unwrap_or(144.0),
            }
        },
        transparent: args.transparent,
        pages: args.pages.clone(),
    };
    let mut names: Vec<String> = Vec::new();
    // A file that cannot be written is no fault of the document.
    let mut broken = None;
    let result = medu::render_pages(input, &options, &mut |number, count, file| {
        let several = options.chosen(count)?.len() > 1;
        if output == "-" && several {
            let e = "standard output holds one page only; choose it with --pages".to_owned();
            broken = Some(e.clone());
            return Err(e);
        }
        let name = if output == "-" {
            output.to_owned()
        } else {
            page_name(output, number, count, several)
        };
        write_output(&name, &file).inspect_err(|e| broken = Some(e.clone()))?;
        names.push(name);
        Ok(())
    });
    if let Some(e) = broken {
        return Err(e);
    }
    match result {
        Ok(out) => {
            if args.json && output != "-" {
                println!(
                    "{}",
                    safe_json(
                        &serde_json::json!({
                            "ok": true, "pages": out.pages, "files": names, "warnings": out.warnings
                        })
                        .to_string()
                    )
                );
            } else {
                for w in &out.warnings {
                    eprintln!("warning: {}", shown(w));
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            report(&e, args.json);
            let options = matches!(e, medu::Error::Options(_));
            Ok(ExitCode::from(if options { 2 } else { 1 }))
        }
    }
}

/// Says what there is to know about the signatures of a PDF.
fn verify(args: &Args) -> Result<ExitCode, String> {
    use medu::sign::Status;
    let pdf = read_input(args.input.as_ref().ok_or("verify needs a signed PDF")?)?;
    if args.version.is_some() != args.output.is_some() {
        return Err("verify needs --version <number> and -o <output.pdf> together".into());
    }
    let mut trust = medu::sign::Trust::new();
    type Add = fn(&mut medu::sign::Trust, &[u8]) -> Result<(), String>;
    let given: [(&[String], Add); 4] = [
        (&args.trust, medu::sign::Trust::add_anchors),
        (
            args.certificates.as_slice(),
            medu::sign::Trust::add_certificates,
        ),
        (&args.lists, medu::sign::Trust::add_list),
        (&args.answers, medu::sign::Trust::add_answer),
    ];
    for (paths, add) in given {
        for path in paths {
            add(&mut trust, &read_input(path)?).map_err(|e| format!("cannot use {path}: {e}"))?;
            if let Some(output) = &args.output {
                keep(output, "-o", &[(&Some(path.clone()), "a file handed over")])?;
            }
        }
    }
    let date = if args.signing.date.is_empty() {
        now()
    } else {
        args.signing.date.clone()
    };
    let verdict =
        medu::sign::verify(&pdf, &trust, &date).map_err(|e| format!("cannot verify it: {e}"))?;
    if let (Some(number), Some(output)) = (args.version, &args.output) {
        let part = verdict
            .signed(&pdf, number)
            .ok_or_else(|| format!("cannot write it: there is no signature {number}"))?;
        keep(output, "-o", &[(&args.input, "the PDF")])?;
        Waiting::new(output, part)?.finish()?;
    }
    let status = |s: &Status| match s {
        Status::Good => ("good", None),
        Status::Withdrawn(why) => ("withdrawn", Some(why.clone())),
        Status::Unknown(why) => ("unknown", Some(why.clone())),
    };
    // What goes to the output is the file itself if that is asked for.
    let say = |text: String| {
        if args.output.as_deref() == Some("-") {
            eprintln!("{text}");
        } else {
            println!("{text}");
        }
    };
    if args.json {
        let all: Vec<_> = verdict
            .signatures
            .iter()
            .map(|s| {
                serde_json::json!({
                    "kind": if s.is_time_mark { "time" } else { "signature" },
                    "signer": s.signer,
                    "issuer": s.issuer,
                    "intact": s.intact.is_ok(),
                    "intact_why_not": s.intact.as_ref().err(),
                    "trusted": s.trusted.is_ok(),
                    "trusted_why_not": s.trusted.as_ref().err(),
                    "status": status(&s.status).0,
                    "status_why": status(&s.status).1,
                    "covers": s.covers,
                    "covers_whole_file": s.is_last,
                    "proven_time": s.proven_time,
                    "claimed_time": s.claimed_time,
                    "notes": s.notes,
                })
            })
            .collect();
        let about = serde_json::json!({
            "good": verdict.is_good, "why_not": verdict.why, "signatures": all,
        });
        say(safe_json(&about.to_string()));
    } else {
        for (i, s) in verdict.signatures.iter().enumerate() {
            let what = if s.is_time_mark {
                "time mark"
            } else {
                "signature"
            };
            say(format!("{what} {} by {}", i + 1, shown(&s.signer)));
            say(format!("  certificate given out by {}", shown(&s.issuer)));
            let line = |name: &str, r: &Result<(), String>| match r {
                Ok(()) => format!("  {name}: yes"),
                Err(why) => format!("  {name}: no, {}", shown(why)),
            };
            say(line("as it was signed", &s.intact));
            say(line("trusted", &s.trusted));
            say(match &s.status {
                Status::Good => "  withdrawn: no".into(),
                Status::Withdrawn(why) => format!("  withdrawn: yes, {}", shown(why)),
                Status::Unknown(why) => format!("  withdrawn: not known, {}", shown(why)),
            });
            match (&s.proven_time, &s.claimed_time) {
                (Some(t), _) => say(format!("  time: {t}, as a time service says")),
                (None, Some(t)) => say(format!("  time: {t}, as the signer says")),
                _ => {}
            }
            say(if s.is_last {
                "  covers the whole file".into()
            } else {
                format!("  covers the first {} of {} bytes", s.covers, pdf.len())
            });
            for note in &s.notes {
                say(format!("  note: {}", shown(note)));
            }
        }
        for why in &verdict.why {
            say(format!("not good: {}", shown(why)));
        }
        if verdict.is_good {
            say("all signatures are good".into());
        }
    }
    Ok(if verdict.is_good {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn run() -> Result<ExitCode, String> {
    let args = parse_args()?;
    match args.command.as_str() {
        "schema" => {
            let text = match args.input.as_deref() {
                None => serde_json::to_string_pretty(&medu::schema()).map_err(|e| e.to_string())?,
                // For those who read little at once, without room between.
                Some(name) => medu::schema_of(name)
                    .ok_or_else(|| no_topic(name))?
                    .to_string(),
            };
            println!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        "example" => {
            let text = match args.input.as_deref() {
                None => medu::topics().join("\n"),
                Some(name) => medu::example(name).ok_or_else(|| no_topic(name))?,
            };
            println!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        "template" => template(&args),
        "fonts" => {
            let book = load_fonts(&args.fonts)?;
            for family in book.families() {
                println!("{}", shown(family));
            }
            Ok(ExitCode::SUCCESS)
        }
        "check" | "render" | "expand" | "invoice" => {
            let input = args.input.as_deref().ok_or("no input file given")?;
            let bytes = read_input(input)?;
            if is_pdf(&bytes) {
                return Err(pdf_given(&args.command, input, bytes.len()));
            }
            let text =
                String::from_utf8(bytes).map_err(|_| format!("{input} is not UTF-8 text"))?;
            let limits = medu::Limits::default();
            let text = match args.theme.as_deref() {
                None => text,
                Some(path) => match medu::theme::apply(&text, &read_json(path)?, &limits) {
                    Ok(text) => text,
                    Err(e) => {
                        report(&e, args.json);
                        return Ok(ExitCode::from(1));
                    }
                },
            };
            let data = load_tables(&args, load_data(&args.data)?)?;
            if args.command == "expand" {
                return Ok(match medu::expand(&text, data.as_ref(), &limits) {
                    Ok(filled) => {
                        let text =
                            serde_json::to_string_pretty(&filled).map_err(|e| e.to_string())?;
                        println!("{}", safe_json(&text));
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        report(&e, args.json);
                        ExitCode::from(1)
                    }
                });
            }
            if args.command == "check" {
                let (fonts, files) = (load_fonts(&args.fonts)?, load_files(&args.files)?);
                let input = medu::Input {
                    json: &text,
                    data: data.as_ref(),
                    fonts: &fonts,
                    files: &files,
                    limits: &limits,
                };
                return Ok(match medu::check(&input) {
                    Ok(seen) => {
                        if args.json {
                            let about = serde_json::json!({
                                "ok": true, "pages": seen.pages, "warnings": seen.warnings
                            });
                            println!("{}", safe_json(&about.to_string()));
                        } else {
                            for w in &seen.warnings {
                                eprintln!("warning: {}", shown(w));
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
            let format = Format::of(&args, output)?;
            if matches!(format, Format::Svg | Format::Png) {
                return render_pictures(&args, &input, output, format);
            }
            if !args.pages.is_empty() || args.ppi.is_some() || args.transparent {
                return Err("--pages, --ppi and --transparent are for SVG and PNG".into());
            }
            let made = if format == Format::Html {
                medu::render_html(&input).map(|out| (out.html.into_bytes(), None, out.warnings))
            } else {
                medu::render(&input).map(|out| (out.pdf, Some(out.pages), out.warnings))
            };
            match made {
                Ok((file, pages, warnings)) => {
                    write_output(output, &file)?;
                    if args.json && output != "-" {
                        let mut about = serde_json::json!({ "ok": true, "warnings": warnings });
                        if let Some(pages) = pages {
                            about["pages"] = pages.into();
                        }
                        println!("{}", safe_json(&about.to_string()));
                    } else {
                        for w in &warnings {
                            eprintln!("warning: {}", shown(w));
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
        "sign" => {
            let need = |what: &Option<String>, name: &str| {
                what.clone().ok_or_else(|| format!("sign needs {name}"))
            };
            let pdf = read_input(&need(&args.input, "a PDF")?)?;
            let output = need(&args.output, "-o <output.pdf>")?;
            let secret = [
                (&args.key, "--key"),
                (&args.certificates, "--certificates"),
                (&args.password, "--password-file"),
                (&args.owner_password, "--owner-password-file"),
            ];
            keep(&output, "-o", &secret)?;
            if let Some(request) = &args.time_request {
                let what = "--time-request";
                keep(request, what, &secret)?;
                keep(
                    request,
                    what,
                    &[(&args.output, "-o"), (&args.input, "the PDF")],
                )?;
            }
            let text = |path: String| {
                String::from_utf8(read_input(&path)?)
                    .map_err(|_| format!("{path} is not a PEM file"))
            };
            let key = text(need(&args.key, "--key <key.pem>")?)?;
            let chain = text(need(&args.certificates, "--certificates <chain.pem>")?)?;
            let mut about = args.signing;
            if about.date.is_empty() {
                about.date = now();
            }
            about.wants_time = args.time_request.is_some();
            // Passwords come in files, since everybody on the computer can
            // read a command line.
            let password = |path: &Option<String>| {
                let Some(path) = path else { return Ok(None) };
                String::from_utf8(read_input(path)?)
                    .map(|p| Some(p.trim_end_matches(['\r', '\n']).to_owned()))
                    .map_err(|_| format!("{path} is not a text file"))
            };
            let setup = medu::model::Encryption {
                password: password(&args.password)?,
                owner_password: password(&args.owner_password)?,
                allow: None,
            };
            let is_locked = setup.password.is_some() || setup.owner_password.is_some();
            let look = match &args.look {
                Some(path) => {
                    keep(&output, "-o", &[(&args.look, "--look")])?;
                    Some((path, read_input(path)?))
                }
                None => None,
            };
            let mut files = load_files(&args.files)?;
            let fonts = load_fonts(&args.fonts)?;
            let signed = medu::sign::Signer::from_pem(&key, &chain)
                .and_then(|signer| {
                    if let Some((path, data)) = look {
                        let json = if data.trim_ascii_start().starts_with(b"{") {
                            String::from_utf8(data).map_err(|_| format!("{path} is not UTF-8"))?
                        } else {
                            if !files.insert("the look", data) {
                                return Err(format!("{path} is too large"));
                            }
                            serde_json::json!({ "medu": 1, "content": [{
                                "type": "image", "src": "the look", "alt": "",
                                "width": "100%", "height": "100%", "fit": "contain"
                            }] })
                            .to_string()
                        };
                        let input = medu::Input {
                            json: &json,
                            data: None,
                            fonts: &fonts,
                            files: &files,
                            limits: &medu::Limits::default(),
                        };
                        let (look, warnings) =
                            medu::sign::draw_look(&pdf, &signer, &about, &input)?;
                        for w in warnings {
                            eprintln!("warning: {}", shown(&w));
                        }
                        about.look = Some(look);
                    }
                    if is_locked {
                        medu::sign::sign_encrypted(&pdf, &signer, &about, &setup)
                    } else {
                        medu::sign::sign(&pdf, &signer, &about)
                    }
                })
                .and_then(|pdf| {
                    let wanted = about.wants_time.then(|| medu::sign::time_request(&pdf));
                    Ok((pdf, wanted.transpose()?))
                });
            match signed {
                Ok((pdf, request)) => {
                    // The question goes first: without it the signed file
                    // would wait for a time that nobody can ask for.
                    if let (Some(path), Some(request)) = (&args.time_request, request) {
                        // Whether the signed file can be written shows before
                        // the question is.
                        let waiting = Waiting::new(&output, &pdf)?;
                        let is_new = std::fs::symlink_metadata(path).is_err();
                        write_output(path, &request)?;
                        // Two names that differ for Medu can be one for the
                        // computer, which is known once the file is there.
                        let written = if is_same(path, &output) {
                            Err("--time-request needs another file than -o".into())
                        } else {
                            waiting.finish()
                        };
                        if written.is_err() && is_new && path != "-" {
                            // Nothing is left to ask a time for.
                            let _ = std::fs::remove_file(path);
                        }
                        written?;
                    } else {
                        Waiting::new(&output, &pdf)?.finish()?;
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(e) => {
                    eprintln!("not signed: {}", shown(&e));
                    Ok(ExitCode::from(1))
                }
            }
        }
        "timestamp" => {
            let need = |what: &Option<String>, name: &str| {
                what.clone()
                    .ok_or_else(|| format!("timestamp needs {name}"))
            };
            let pdf = read_input(&need(&args.input, "a signed PDF")?)?;
            let output = need(&args.output, "-o <output.pdf>")?;
            keep(&output, "-o", &[(&args.answer, "--answer")])?;
            let answer = read_input(&need(&args.answer, "--answer <time.tsr>")?)?;
            match medu::sign::add_time(&pdf, &answer) {
                Ok((pdf, time)) => {
                    Waiting::new(&output, &pdf)?.finish()?;
                    eprintln!("the time service says {time}");
                    Ok(ExitCode::SUCCESS)
                }
                Err(e) => {
                    eprintln!("no time was added: {}", shown(&e));
                    Ok(ExitCode::from(1))
                }
            }
        }
        "verify" => verify(&args),
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command {other}")),
    }
}

/// How the message about a name that is no element or part begins.
const NO_TOPIC: &str = "there is no element or part ";

/// How a message about an input that is no document begins.
const NOT_JSON: &str = "this is no Medu document: ";

/// Whether the bytes are a PDF file and no document: `%PDF-` comes first, or
/// near the beginning of something that is no text at all, as readers of PDF
/// allow some bytes before it.
fn is_pdf(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let start = head
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(0);
    // "%PDF-1.7": the header with its version.
    let header = |w: &[u8]| {
        w.starts_with(b"%PDF-") && w[5].is_ascii_digit() && w[6] == b'.' && w[7].is_ascii_digit()
    };
    let first = head.get(start);
    head[start..].windows(8).next().is_some_and(header)
        || (first != Some(&b'{')
            && std::str::from_utf8(head).is_err_and(|e| e.error_len().is_some())
            && head.windows(8).any(header))
}

/// Whether a path can be written into a command as it is, between single
/// quotes, and be read back the same by a person.
fn is_plain_path(path: &str) -> bool {
    !path.is_empty() && path != "-" && path.chars().all(|c| !acts(c) && c != '\'')
}

/// What to do with a PDF that was given where a document was wanted.
fn pdf_given(command: &str, input: &str, size: usize) -> String {
    let name = shown(input);
    let start = format!("{NOT_JSON}{name} is a PDF, and Medu reads documents written as JSON.");
    if command == "invoice" {
        return format!(
            "{start} medu invoice writes the XML of an invoice from the document it was made from; it does not read it out of a PDF."
        );
    }
    if size > medu::image::MAX_FILE_BYTES {
        return format!(
            "{start} It is too large to be shown as a picture: a file may have at most {} bytes.",
            medu::image::MAX_FILE_BYTES
        );
    }
    let path = if is_plain_path(input) {
        format!("'{input}'")
    } else {
        "<the PDF, saved as a file>".into()
    };
    // The name inside the document is fixed, so that nothing of the path has
    // to be written in JSON or can be taken for "name=".
    let doc = serde_json::json!({
        "medu": 1,
        "page": { "margin": "0pt" },
        "content": [{ "type": "image", "src": "page.pdf", "page": 1, "width": "100%", "alt": "page 1" }]
    });
    format!(
        "{start} To see a page of a PDF as a picture, show it in a document and render that, \
for example with page.json holding
{doc}
and then: medu render page.json --file page.pdf={path} -o page.png"
    )
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            // How Medu is used does not help with a file that is missing.
            let usage = if ["cannot ", NOT_JSON, NO_TOPIC]
                .iter()
                .any(|start| message.starts_with(start))
            {
                String::new()
            } else {
                format!("\n\n{USAGE}")
            };
            eprintln!("medu: {}{usage}", shown(&message));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_read() {
        assert_eq!(parse_pages("2"), Ok(vec![(2, 2)]));
        assert_eq!(
            parse_pages("1, 3-5,8-,-2"),
            Ok(vec![(1, 1), (3, 5), (8, usize::MAX), (1, 2)])
        );
        for bad in ["", "0", "a", "5-3", "1,,2", "-", "+1", "1-2-3"] {
            assert!(parse_pages(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn times_are_written() {
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_767_225_599, "2025-12-31T23:59:59Z"),
            (1_767_225_600, "2026-01-01T00:00:00Z"),
        ] {
            assert_eq!(time_of(seconds), text);
        }
    }

    #[test]
    fn files_are_named() {
        assert_eq!(page_name("a.png", 1, 1, false), "a.png");
        assert_eq!(page_name("a.png", 3, 12, true), "a-3.png");
        assert_eq!(page_name("x.y/a", 3, 12, true), "x.y/a-3");
        assert_eq!(page_name("a-{0p}-{t}.svg", 3, 12, true), "a-03-12.svg");
        assert_eq!(page_name("{p}.svg", 3, 12, false), "3.svg");
        assert_eq!(page_name("ü{t}.png", 2, 3, true), "ü3-2.png");
    }
}
