//! Tables from spreadsheets and databases (CSV) as data for a template.
//!
//! The first line names the columns. A column holds numbers only if every
//! cell in it can be nothing else: `007` stays a text, and so does `1.234`
//! where it might be meant as a thousand and more. A wrong guess would be a
//! wrong amount in an invoice.

use serde_json::{Map, Value};

use crate::format::Decimal;

/// How a file is written, as far as the caller knows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CsvOptions {
    /// What stands between the cells. By default the first line tells: a
    /// comma, a semicolon, a tab or a bar.
    pub delimiter: Option<char>,
    /// What stands before the decimal places, `.` or `,`. Once it is known,
    /// the other one may separate thousands.
    pub decimal: Option<char>,
}

/// The largest file.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// The most columns.
const MAX_COLUMNS: usize = 1000;
/// The most cells.
const MAX_CELLS: usize = 1_000_000;
/// Digits that a number of JSON keeps exactly.
const MAX_DIGITS: usize = 15;

/// Reads a table as a list with one object for each line. The names of the
/// columns are made fit for paths: "Unit price" becomes `Unit_price`.
///
/// ```
/// let rows = medu::csv::read(b"item;price\nPen;1,50\n", Default::default()).unwrap();
/// assert_eq!(rows, serde_json::json!([{ "item": "Pen", "price": 1.5 }]));
/// ```
pub fn read(bytes: &[u8], options: CsvOptions) -> Result<Value, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("the table is larger than {} MB", MAX_BYTES >> 20));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "the table is not UTF-8 text; save it as \"CSV UTF-8\"".to_owned())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !matches!(options.decimal, None | Some('.' | ',')) {
        return Err("decimal places follow a point or a comma".into());
    }
    let delimiter = match options.delimiter {
        Some(c) if c == '"' || c.is_control() && c != '\t' || c.is_alphanumeric() => {
            return Err(format!("{c:?} cannot stand between cells"));
        }
        Some(c) => c,
        None => guess_delimiter(text),
    };

    let mut lines = Lines {
        rest: text,
        line: 1,
        delimiter,
    };
    let Some((_, head)) = lines.next_row(MAX_COLUMNS)? else {
        return Err("the table is empty; its first line names the columns".into());
    };
    let mut names: Vec<String> = Vec::with_capacity(head.len());
    for (i, cell) in head.iter().enumerate() {
        let name = path_name(cell);
        if name.is_empty() {
            return Err(format!("column {} of the table has no name", i + 1));
        }
        if names.contains(&name) {
            return Err(format!("two columns of the table are named \"{name}\""));
        }
        names.push(name);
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

    let kinds: Vec<Option<char>> = (0..names.len())
        .map(|i| number_column(rows.iter().map(|r| r[i].as_str()), options.decimal))
        .collect();
    let rows = rows.into_iter().map(|row| {
        let cells = names.iter().zip(&kinds).zip(row);
        let object: Map<String, Value> = cells
            .map(|((name, decimal), cell)| {
                let value = match decimal {
                    _ if cell.trim().is_empty() => Value::Null,
                    Some(decimal) => number(&cell, *decimal)
                        .map(crate::template::json_number)
                        .unwrap_or(Value::String(cell)),
                    None => Value::String(cell),
                };
                (name.clone(), value)
            })
            .collect();
        Value::Object(object)
    });
    Ok(Value::Array(rows.collect()))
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

/// Whether all cells of a column are numbers, and what stands before their
/// decimal places.
fn number_column<'a>(
    cells: impl Iterator<Item = &'a str> + Clone,
    decimal: Option<char>,
) -> Option<char> {
    let cells = cells.filter(|c| !c.trim().is_empty());
    cells.clone().next()?;
    if let Some(decimal) = decimal {
        return cells
            .clone()
            .all(|c| number(c, decimal).is_some())
            .then_some(decimal);
    }
    // Without being told, only what cannot be read in two ways is a number.
    let unclear = |c: &str| {
        let c = c.trim().trim_start_matches('-');
        c.split_once(['.', ',']).is_some_and(|(whole, places)| {
            places.contains(['.', ','])
                || (places.len() == 3 && whole.len() <= 3 && !whole.starts_with('0'))
        })
    };
    if cells.clone().any(unclear) {
        return None;
    }
    ['.', ',']
        .into_iter()
        .find(|d| cells.clone().all(|c| number(c, *d).is_some()))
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
            // These might be something else.
            (&["1.234"], json!(["1.234"])),
            (&["1,234"], json!(["1,234"])),
            (&["1.234,50"], json!(["1.234,50"])),
            (&["1.5", "1,5"], json!(["1.5", "1,5"])),
            (&["007", "12"], json!(["007", "12"])),
            (&["+49", "12"], json!(["+49", "12"])),
            (&["1e5"], json!(["1e5"])),
            (&["12", "x"], json!(["12", "x"])),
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
    fn a_known_comma_settles_it() {
        let read = |text: &str, decimal| {
            let options = CsvOptions {
                decimal: Some(decimal),
                delimiter: Some(';'),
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
                decimal: None,
            };
            assert!(read(b"a\n1", options).is_err(), "{delimiter:?}");
        }
        let wide = ",".repeat(MAX_COLUMNS + 5);
        assert!(read(wide.as_bytes(), CsvOptions::default()).is_err());
    }
}
