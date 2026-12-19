//! Tables from spreadsheets and databases (CSV) as data for a template.
//!
//! The first line names the columns. A column holds numbers if all its cells
//! with digits are written like numbers; `007` is a text. Where `1.234` might
//! be a little more than one or a thousand and more, the caller has to say
//! which: a wrong guess would be a wrong amount in an invoice.

use serde_json::{Map, Value};

use crate::format::Decimal;

/// How a file is written, as far as the caller knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CsvOptions {
    /// What stands between the cells. By default the first line tells: a
    /// comma, a semicolon, a tab or a bar.
    pub delimiter: Option<char>,
    /// What stands before the decimal places, `.` or `,`. Once it is known,
    /// the other one may separate thousands.
    pub decimal: Option<char>,
    /// Columns that stay as they are written, such as article numbers: the
    /// names as they are used in paths, or as they stand in the table.
    pub texts: Vec<String>,
}

/// The largest file.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// The most columns.
const MAX_COLUMNS: usize = 1000;
/// The most cells.
const MAX_CELLS: usize = 1_000_000;
/// Digits that a number of JSON keeps exactly.
const MAX_DIGITS: usize = 15;

/// A table as [`table`] reads it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    /// The names of the columns as the first line has them, without space
    /// around them.
    pub columns: Vec<String>,
    /// The names made fit for paths, as [`read`] uses them.
    pub names: Vec<String>,
    /// The rows, each with one value for every column: a number, a text, or
    /// `null` for a cell that is empty.
    pub rows: Vec<Vec<Value>>,
}

/// Reads a table as a list with one object for each line. The names of the
/// columns are made fit for paths: "Unit price" becomes `Unit_price`.
///
/// ```
/// let rows = medu_template::csv::read(b"item;price\nPen;1,50\n", Default::default()).unwrap();
/// assert_eq!(rows, serde_json::json!([{ "item": "Pen", "price": 1.5 }]));
/// ```
pub fn read(bytes: &[u8], options: CsvOptions) -> Result<Value, String> {
    let Table { names, rows, .. } = table(bytes, options)?;
    let rows = rows.into_iter().map(|row| {
        let object: Map<String, Value> = names.iter().cloned().zip(row).collect();
        Value::Object(object)
    });
    Ok(Value::Array(rows.collect()))
}

/// Reads a table and keeps the names of its columns as they are written.
///
/// ```
/// let table = medu_template::csv::table(b"Unit price\n1.5\n", Default::default()).unwrap();
/// assert_eq!((&*table.columns[0], &*table.names[0]), ("Unit price", "Unit_price"));
/// assert_eq!(table.rows, [[serde_json::json!(1.5)]]);
/// ```
pub fn table(bytes: &[u8], options: CsvOptions) -> Result<Table, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("the table is larger than {} MB", MAX_BYTES >> 20));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "the table is not UTF-8 text; save it as \"CSV UTF-8\"".to_owned())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !matches!(options.decimal, None | Some('.' | ',')) {
        return Err("decimal places follow a point or a comma".into());
    }
    // Excel can be told the separator in a line of its own.
    let mut rest = text.strip_prefix("sep=").map(str::chars);
    let told = rest.as_mut().and_then(Iterator::next);
    let after = rest.map_or("", |r| r.as_str());
    let (text, told) = match (
        told,
        after.strip_prefix("\r\n").or(after.strip_prefix('\n')),
    ) {
        (Some(c), Some(after)) => (after, Some(c)),
        _ => (text, None),
    };
    let delimiter = match options.delimiter.or(told) {
        Some(c) if c == '"' || c.is_control() && c != '\t' || c.is_alphanumeric() => {
            return Err(format!("{c:?} cannot stand between cells"));
        }
        Some(c) => c,
        None => guess_delimiter(text),
    };

    let mut lines = Lines {
        rest: text,
        line: 1 + usize::from(told.is_some()),
        delimiter,
    };
    let Some((_, head)) = lines.next_row(MAX_COLUMNS)? else {
        return Err("the table is empty; its first line names the columns".into());
    };
    let mut names: Vec<String> = Vec::with_capacity(head.len());
    let mut columns: Vec<String> = Vec::with_capacity(head.len());
    for (i, cell) in head.iter().enumerate() {
        let name = path_name(cell);
        if name.is_empty() {
            return Err(format!("column {} of the table has no name", i + 1));
        }
        if names.contains(&name) {
            return Err(format!("two columns of the table are named \"{name}\""));
        }
        names.push(name);
        columns.push(cell.trim().to_owned());
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    while let Some((line, row)) = lines.next_row(names.len())? {
        if row.len() != names.len() {
            return Err(format!(
                "line {line} of the table has {} cells instead of {}",
                row.len(),
                names.len()
            ));
        }
        rows.push(row);
        if rows.len() * names.len() > MAX_CELLS {
            return Err(format!("the table has more than {MAX_CELLS} cells"));
        }
    }

    let known = |t: &&String| names.contains(t) || columns.contains(t);
    if let Some(name) = options.texts.iter().find(|t| !known(t)) {
        return Err(format!(
            "the table has no column \"{name}\"; its columns are {}",
            names.join(", ").chars().take(500).collect::<String>()
        ));
    }
    let mut kinds: Vec<Option<char>> = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let text = |t: &String| t == name || *t == columns[i];
        kinds.push(if options.texts.iter().any(text) {
            None
        } else {
            number_column(rows.iter().map(|r| r[i].as_str()), options.decimal)
                .map_err(|cell| unclear(name, cell))?
        });
    }
    let rows = rows.into_iter().map(|row| {
        let cells = kinds.iter().zip(row).map(|(decimal, cell)| match decimal {
            _ if cell.trim().is_empty() => Value::Null,
            Some(decimal) => number(&cell, *decimal)
                .map(Decimal::to_json)
                .unwrap_or(Value::String(cell)),
            None => Value::String(cell),
        });
        cells.collect()
    });
    let rows = rows.collect();
    Ok(Table {
        columns,
        names,
        rows,
    })
}

/// The separator that is in the first line most often, outside quotes.
fn guess_delimiter(text: &str) -> char {
    let mut counts = [(',', 0usize), (';', 0), ('\t', 0), ('|', 0)];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' | '\r' if !quoted => break,
            _ if !quoted => {
                for (d, n) in &mut counts {
                    *n += usize::from(*d == c);
                }
            }
            _ => {}
        }
    }
    // Of several with the same count the first wins.
    counts
        .into_iter()
        .rev()
        .max_by_key(|(_, n)| *n)
        .map_or(',', |(d, _)| d)
}

/// A name of a column that a path in a placeholder can hold.
fn path_name(cell: &str) -> String {
    let mut out = String::new();
    for c in cell.trim().chars().take(64) {
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    while out.ends_with('_') && !cell.trim().ends_with('_') {
        out.pop();
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// Takes the rows off a text one by one.
struct Lines<'a> {
    rest: &'a str,
    line: usize,
    delimiter: char,
}

impl Lines<'_> {
    /// The next row that is not empty, and the line it begins in.
    fn next_row(&mut self, max_columns: usize) -> Result<Option<(usize, Vec<String>)>, String> {
        loop {
            if self.rest.is_empty() {
                return Ok(None);
            }
            let line = self.line;
            let mut row = Vec::new();
            loop {
                let more = self.cell(&mut row)?;
                if !more {
                    break;
                }
                if row.len() > max_columns {
                    return Err(format!(
                        "line {line} of the table has more than {max_columns} cells"
                    ));
                }
            }
            if row.len() > 1 || row.iter().any(|c| !c.is_empty()) {
                return Ok(Some((line, row)));
            }
        }
    }

    /// Takes one cell. Returns whether another follows in the same row.
    fn cell(&mut self, row: &mut Vec<String>) -> Result<bool, String> {
        let mut cell = String::new();
        if let Some(rest) = self.rest.strip_prefix('"') {
            let start = self.line;
            self.rest = rest;
            loop {
                let Some(end) = self.rest.find('"') else {
                    return Err(format!(
                        "a quotation mark in line {start} of the table is not closed"
                    ));
                };
                let part = &self.rest[..end];
                self.line += part.matches('\n').count();
                cell.push_str(part);
                self.rest = &self.rest[end + 1..];
                // Two quotation marks stand for one.
                match self.rest.strip_prefix('"') {
                    Some(rest) => {
                        cell.push('"');
                        self.rest = rest;
                    }
                    None => break,
                }
            }
        }
        let delimiter = self.delimiter;
        let end = self
            .rest
            .find([delimiter, '\n', '\r'])
            .unwrap_or(self.rest.len());
        cell.push_str(&self.rest[..end]);
        row.push(cell);
        self.rest = &self.rest[end..];
        if let Some(rest) = self.rest.strip_prefix(delimiter) {
            self.rest = rest;
            return Ok(true);
        }
        if !self.rest.is_empty() {
            self.rest = self
                .rest
                .strip_prefix("\r\n")
                .unwrap_or_else(|| &self.rest[1..]);
            self.line += 1;
        }
        Ok(false)
    }
}

fn unclear(column: &str, cell: &str) -> String {
    let cell: String = cell.trim().chars().take(40).collect();
    format!(
        "the numbers in the column \"{column}\" can be read in two ways: {cell} may have decimal places or thousands. Say what stands before decimal places (--decimal , or --decimal .), or that the column is text (--csv-text <table>.{column})"
    )
}

/// Whether all cells of a column that have digits are numbers, and what
/// stands before their decimal places. The error is a cell that can be read
/// in two ways.
fn number_column<'a>(
    cells: impl Iterator<Item = &'a str> + Clone,
    decimal: Option<char>,
) -> Result<Option<char>, &'a str> {
    // A remark such as "n/a" says nothing about the others.
    let cells = cells.filter(|c| c.bytes().any(|b| b.is_ascii_digit()));
    if cells.clone().next().is_none() {
        return Ok(None);
    }
    let all = |d: char| cells.clone().all(|c| number(c, d).is_some());
    if let Some(decimal) = decimal {
        return Ok(all(decimal).then_some(decimal));
    }
    let Some(found) = ['.', ','].into_iter().find(|d| all(*d)) else {
        return Ok(None);
    };
    let mut marked = cells.clone().filter(|c| c.contains(['.', ',']));
    let Some(example) = marked.clone().next() else {
        return Ok(Some(found));
    };
    // One cell that can be nothing else tells how the others are meant.
    let other = if found == '.' { ',' } else { '.' };
    if marked.any(|c| number(c, other).is_none() && c.contains(found)) {
        Ok(Some(found))
    } else {
        Err(example)
    }
}

/// Reads a number if it is written the way numbers are and codes are not.
fn number(cell: &str, decimal: char) -> Option<Decimal> {
    let cell = cell.trim();
    let digits = cell.strip_prefix('-').unwrap_or(cell);
    let (whole, places) = match digits.split_once(decimal) {
        Some((_, "")) => return None,
        Some((whole, places)) => (whole, places),
        None => (digits, ""),
    };
    let thousands = if decimal == ',' { '.' } else { ',' };
    let mut groups = whole.split(thousands);
    let first = groups.next()?;
    let grouped = whole.contains(thousands);
    let rest: Vec<&str> = groups.collect();
    let only_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if first.is_empty()
        || !only_digits(first)
        || !only_digits(places)
        || (first.len() > 1 && first.starts_with('0'))
        || (grouped && (first.len() > 3 || first == "0"))
        || !rest.iter().all(|g| g.len() == 3 && only_digits(g))
    {
        return None;
    }
    let whole = whole.replace(thousands, "");
    if whole.len() + places.len() > MAX_DIGITS {
        return None;
    }
    let sign = if cell.starts_with('-') { "-" } else { "" };
    Decimal::parse(&format!("{sign}{whole}.{places}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn auto(text: &str) -> Value {
        read(text.as_bytes(), CsvOptions::default()).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    #[test]
    fn cells_are_read_as_written() {
        let rows = auto(
            "\u{feff}name,note\r\n\"Doe, Jane\",\"said \"\"hi\"\"\"\r\n\r\nMax,\"two\nlines\"\r\nÄ,\n",
        );
        assert_eq!(
            rows,
            json!([
                { "name": "Doe, Jane", "note": "said \"hi\"" },
                { "name": "Max", "note": "two\nlines" },
                { "name": "Ä", "note": null },
            ])
        );
        for text in ["a;b\n1;2", "a\tb\n1\t2", "a|b\n1|2", "\"a\";b\n1;2\n\n"] {
            assert_eq!(auto(text), json!([{ "a": 1, "b": 2 }]), "{text}");
        }
        assert_eq!(auto("a,b\n"), json!([]));
    }

    #[test]
    fn only_clear_numbers_are_numbers() {
        for (cells, values) in [
            (&["1", "-2", "0"][..], json!([1, -2, 0])),
            (&["1.5", "20", ""], json!([1.5, 20, null])),
            (&["1,5", "20,25"], json!([1.5, 20.25])),
            (&["0.125"], json!([0.125])),
            (&["1234.567"], json!([1234.567])),
            (&["1.234,50"], json!([1234.5])),
            (&["1.234", "1.5"], json!([1.234, 1.5])),
            (&["1.234", "1,50"], json!([1234, 1.5])),
            (&["1,50", "n/a", "-"], json!([1.5, "n/a", "-"])),
            // These are something else.
            (&["12", "12 a"], json!(["12", "12 a"])),
            (&["1.5", "1,5"], json!(["1.5", "1,5"])),
            (&["007", "12"], json!(["007", "12"])),
            (&["+49", "12"], json!(["+49", "12"])),
            (&["1e5"], json!(["1e5"])),
            (&["12", "x"], json!([12, "x"])),
            (&["1234567890123456789"], json!(["1234567890123456789"])),
            (&["1."], json!(["1."])),
            (&[".5"], json!([".5"])),
            (&["-"], json!(["-"])),
        ] {
            let text = format!("n;x\n{};\n", cells.join(";\n"));
            let rows = auto(&text);
            let got: Vec<&Value> = rows
                .as_array()
                .expect("rows")
                .iter()
                .map(|r| &r["n"])
                .collect();
            assert_eq!(json!(got), values);
        }
    }

    #[test]
    fn what_can_be_read_in_two_ways_is_asked_for() {
        for cells in ["1.234", "1,234", "1.234\nn/a", "1.234.567", "-1.234\n5"] {
            let text = format!("n;x\n{}\n", cells.replace('\n', ";\n") + ";");
            let err = read(text.as_bytes(), CsvOptions::default()).expect_err(cells);
            assert!(err.contains("\"n\"") && err.contains("--decimal"), "{err}");
            let options = CsvOptions {
                texts: vec!["n".into()],
                ..CsvOptions::default()
            };
            let rows = read(text.as_bytes(), options).expect("text");
            assert_eq!(rows[0]["n"], json!(cells.split('\n').next()), "{cells}");
        }
        let options = CsvOptions {
            texts: vec!["m".into()],
            ..CsvOptions::default()
        };
        assert!(read(b"n\n1", options).is_err());
    }

    #[test]
    fn excel_may_name_the_separator() {
        for text in ["sep=;\na;b,c\n1;2", "sep=;\r\na;b,c\r\n1;2"] {
            assert_eq!(auto(text), json!([{ "a": 1, "b_c": 2 }]));
        }
        assert_eq!(auto("sep=\n1"), json!([{ "sep": 1 }]));
        let err = read(b"sep=;\na;b\n1", CsvOptions::default()).expect_err("short");
        assert!(err.contains("line 3"), "{err}");
    }

    #[test]
    fn a_known_comma_settles_it() {
        let read = |text: &str, decimal| {
            let options = CsvOptions {
                decimal: Some(decimal),
                delimiter: Some(';'),
                texts: Vec::new(),
            };
            read(text.as_bytes(), options).expect("table")
        };
        assert_eq!(
            read("n\n1.234\n-1.234.567,5\n12,50", ','),
            json!([{ "n": 1234 }, { "n": -1_234_567.5 }, { "n": 12.5 }])
        );
        assert_eq!(
            read("n\n1.234\n1,234", '.'),
            json!([{ "n": 1.234 }, { "n": 1234 }])
        );
        // Thousands stand in groups of three.
        for odd in ["12.34", "1.2345", "1234.567,5", "0.123", "1..234"] {
            assert_eq!(read(&format!("n\n{odd}"), ','), json!([{ "n": odd }]));
        }
    }

    #[test]
    fn names_can_be_used_in_paths() {
        assert_eq!(
            auto("Unit price (€), Größe ,2nd,_x_\na,b,c,d"),
            json!([{ "Unit_price": "a", "Größe": "b", "_2nd": "c", "_x_": "d" }])
        );
    }

    #[test]
    fn a_table_keeps_the_names_as_written() {
        let text = " Unit price ;Art. no.\n1,50;007\n;8\n";
        let options = CsvOptions {
            texts: vec!["Art. no.".into()],
            ..CsvOptions::default()
        };
        let got = table(text.as_bytes(), options).expect("table");
        assert_eq!(got.columns, ["Unit price", "Art. no."]);
        assert_eq!(got.names, ["Unit_price", "Art_no"]);
        assert_eq!(
            got.rows,
            [
                vec![json!(1.5), json!("007")],
                vec![Value::Null, json!("8")]
            ]
        );
    }

    #[test]
    fn broken_tables_say_what_is_wrong() {
        for (text, word) in [
            ("", "empty"),
            ("\n\n", "empty"),
            ("a,b\n1", "line 2"),
            ("a,b\n\"x\ny\",2\n1,2,3", "line 4"),
            ("a,b\n1,\"2", "line 2"),
            ("a,,b\n1,2,3", "column 2"),
            ("a b,a-b\n1,2", "a_b"),
        ] {
            let err = read(text.as_bytes(), CsvOptions::default()).expect_err(text);
            assert!(err.contains(word), "{text:?}: {err}");
        }
        assert!(read(b"a\n\xff", CsvOptions::default()).is_err());
        for delimiter in ['"', '\n', 'a', '5'] {
            let options = CsvOptions {
                delimiter: Some(delimiter),
                ..CsvOptions::default()
            };
            assert!(read(b"a\n1", options).is_err(), "{delimiter:?}");
        }
        let wide = ",".repeat(MAX_COLUMNS + 5);
        assert!(read(wide.as_bytes(), CsvOptions::default()).is_err());
    }
}
