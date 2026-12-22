//! Notices Markdown in texts. Medu prints it as it is, which whoever wrote it
//! hardly wants.

use crate::decode::Cx;

/// What was found of each kind: the first place, and how many there are.
#[derive(Debug, Default)]
pub(crate) struct Marks([Option<(String, usize)>; KINDS.len()]);

/// How each kind looks, and what to write instead.
const KINDS: [(&str, &str); 6] = [
    (
        "\"# \" before a heading",
        r#"{ "type": "heading", "level": 1, "text": "..." }"#,
    ),
    (
        "\"**\" around words",
        r#"{ "type": "strong", "text": "..." }"#,
    ),
    (
        "\"- \" before a point of a list",
        r#"{ "type": "list", "items": ["...", "..."] }"#,
    ),
    ("\"`\" around code", r#"{ "type": "code", "text": "..." }"#),
    (
        "\"[...](...)\" for a link",
        r#"{ "type": "link", "to": "https://...", "text": "..." }"#,
    ),
    (
        "\"|---|\" for a table",
        r#"{ "type": "table", "header": [["..."]], "rows": [["..."]] }"#,
    ),
];

/// Looks at a text of the document that is about to be decoded.
pub(crate) fn look(text: &str, cx: &mut Cx) {
    if !text.contains(['#', '*', '-', '`', '[']) {
        return;
    }
    let in_cell = cx.is_within(&["rows", "header", "footer"]);
    for (i, found) in found(text, in_cell).into_iter().enumerate() {
        if !found {
            continue;
        }
        match &mut cx.marks.0[i] {
            Some((_, n)) => *n += 1,
            None => cx.marks.0[i] = Some((cx.pointer(), 1)),
        }
    }
}

impl Marks {
    /// A warning for each kind that was found.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (found, (look, instead)) in self.0.iter().zip(KINDS) {
            let Some((place, n)) = found else {
                continue;
            };
            let place: String = place.chars().filter(|c| !crate::is_hidden(*c)).collect();
            let more = match n - 1 {
                0 => String::new(),
                1 => " (and at 1 more place)".into(),
                n => format!(" (and at {n} more places)"),
            };
            out.push(format!(
                "the text at {place}{more} has {look}, which is printed as it stands, since Medu reads no Markdown; write {instead}"
            ));
        }
        out
    }
}

/// Which kinds a text has. In a cell of a table "# Units" is a heading of the
/// column, and no Markdown.
fn found(text: &str, in_cell: bool) -> [bool; KINDS.len()] {
    let mut out = [false; KINDS.len()];
    for line in text.lines() {
        let line = line.trim();
        let marks = line.len() - line.trim_start_matches('#').len();
        if let Some(rest) = line[marks..].strip_prefix(' ') {
            // "# 5" is rather the number five, and "# of units" how many.
            let rest = rest.trim_start();
            let is_number = rest.starts_with(|c: char| c.is_ascii_digit())
                || rest.starts_with("of ")
                || in_cell;
            out[0] |= (1..=6).contains(&marks) && !(marks == 1 && is_number);
        }
        // An asterisk before a line is rather a remark, and "- Draft -" stands
        // in the middle.
        let point = line.strip_prefix("- ").filter(|p| !p.ends_with(" -"));
        let is_point = |c: char| c.is_alphabetic() || "*[(\"„“»«".contains(c);
        let point = point.map(str::trim_start);
        out[2] |= point.is_some_and(|p| p.starts_with(is_point) && !is_amount(p));
        let is_rule = |c| matches!(c, '|' | '-' | ':' | ' ');
        out[5] |= line.starts_with('|') && line.contains("--") && line.chars().all(is_rule);
    }
    out[1] = has_pair(text, "**");
    out[3] = text.contains("```") || has_pair(text, "`");
    out[4] = has_link(text);
    out
}

/// Whether there is a link such as `[text](https://...)`. What only looks
/// like a path may be a formula: `a[i](/b)` is no link.
fn has_link(text: &str) -> bool {
    // Goes through the text once, so that long ones take no longer than they
    // are.
    let last = text.rfind(')').unwrap_or(0);
    // The bracket before: whether there is one, and apart from a word.
    let mut open = None;
    let mut before = None;
    for (at, c) in text.char_indices() {
        if c == '[' {
            open = Some(before.is_none_or(|c: char| !c.is_alphanumeric()));
        }
        let to = text[at..].strip_prefix("](").filter(|_| at + 2 < last);
        if let (Some(is_apart), Some(to)) = (open, to) {
            let is = |starts: &[&str]| starts.iter().any(|start| to.starts_with(start));
            if is(&["http://", "https://", "www.", "mailto:"]) || is_apart && is(&["#", "/"]) {
                return true;
            }
        }
        before = Some(c);
    }
    false
}

/// Whether a line that begins with "- " and this is rather a number below
/// zero or a formula, as in "- EUR 5" and "- x + 5".
fn is_amount(point: &str) -> bool {
    let mut words = point.split_whitespace();
    let (Some(first), Some(second)) = (words.next(), words.next()) else {
        return false;
    };
    let is_money = [
        "EUR", "EURO", "Euro", "USD", "CHF", "GBP", "JPY", "SEK", "NOK", "DKK", "PLN", "CZK", "Fr.",
    ]
    .contains(&first);
    let is_sign = ["+", "-", "−", "*", "/", "=", "·", "×", "<", ">"].contains(&second);
    is_money && second.starts_with(|c: char| c.is_ascii_digit())
        || is_sign && first.chars().nth(2).is_none()
}

/// Whether a mark stands before and after some words, as in `a **b** c`. The
/// powers in `2**3**4`, the remarks in `5 €**/6 €**` and the folders in
/// `src/**/*.rs` are none.
fn has_pair(text: &str, mark: &str) -> bool {
    let is_edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    let mut open = false;
    let mut last = 0;
    for (at, _) in text.match_indices(mark) {
        let before = text[..at].chars().next_back();
        let after = text[at + mark.len()..].chars().next();
        // In paths it stands for any folders: "src/**/*.rs".
        let is_path = |c| mark == "**" && c == Some('/');
        let ends = before.is_some_and(|c| !c.is_whitespace())
            && (is_edge(after) || before == Some(':'))
            && !is_path(before);
        if open && ends && at > last {
            return true;
        }
        // "**)" marks a remark.
        let is_start = |c: char| !c.is_whitespace() && !")].,;:!?".contains(c);
        let is_apart = |c: char| c.is_whitespace() || "/([{<>\"'„“”‚‘’»«›‹|*_~:;,–—-".contains(c);
        if before.is_none_or(is_apart) && after.is_some_and(is_start) && !is_path(after) {
            open = true;
            last = at + mark.len();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::found;

    #[test]
    fn markdown_is_told_from_other_texts() {
        for (text, kind) in [
            ("# Titel", 0),
            ("Text\n### 1. Teil", 0),
            ("ein **fettes** Wort", 1),
            ("**alles**", 1),
            ("(**so**)", 1),
            ("**Hinweis:**Text", 1),
            ("- Punkt", 2),
            ("- „Zitat“", 2),
            ("- [x] erledigt", 2),
            ("Liste:\n- **Punkt**", 2),
            ("nimm `cargo test` dazu", 3),
            ("```rust\nfn main() {}\n```", 3),
            ("siehe [hier](https://example.com)", 4),
            ("| a | b |\n|---|---|", 5),
            ("„**so**“ und |**x**|", 1),
            ("***sehr***", 1),
            ("(`/etc/hosts`)", 3),
            ("- EUR und USD", 2),
            ("- Kapitel 3", 2),
            ("[a] siehe[hier](https://example.com)", 4),
            ("[hier](/start)", 4),
            ("**5 €**/Monat", 1),
            ("5 €/**6 €**", 1),
            ("- E-Mail einrichten", 2),
            ("- C++ Kenntnisse", 2),
            ("- ISO 9001 einhalten", 2),
            ("- Salz + Pfeffer", 2),
        ] {
            assert!(found(text, false)[kind], "{text}");
        }
        for text in [
            "#1 in Germany",
            "# of employees",
            "- Entwurf -",
            "**) netto, zzgl. MwSt. **) brutto**",
            "# 5",
            "C# is a language",
            "Größe, Öl - und Straße",
            "-5 °C",
            "- 5 °C",
            "-",
            "– Strich",
            "* Preise inkl. MwSt.",
            "2**3**4",
            "a ** b ** c",
            "****",
            "Preis** und Menge**",
            "it's 5` long",
            "[1](a)",
            "[x]",
            "|x| -- y",
            "####### seven",
            "src/**/*.rs, tests/**/*.rs",
            "**/*.rs und **/*.toml",
            "(10 €**/12 €**)",
            "100 %**/50 %**",
            "(a)**(b)+(c)**(d)",
            "- EUR 5,00",
            "- x + 5",
            "- x² + 5",
            "- Fr. 5.–",
            "src/** und tests/**",
            "a[i](/b)",
        ] {
            let all = found(text, false);
            assert!(!all.contains(&true), "{text}: {all:?}");
        }
        assert!(!found("# Stück", true)[0]);
    }
}
