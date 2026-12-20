//! Literature: reading sources and styles, what citations say, and that odd
//! sources and styles do no harm.

use std::time::{Duration, Instant};

use medu::bib::cite::{Citation, Item, Show, Written, write};
use medu::bib::render::text_of;
use medu::bib::terms::Language;
use medu::bib::{STYLES, Work, csl, import};
use medu::font::FontBook;
use medu::frame::{Frame, Item as Part};
use medu::layout::pages::Layout;
use medu::{Error, Files, Limits};
use serde_json::{Value, json};

const SOURCES: &str = r#"
@string{aw = "Addison-Wesley"}
@book{tex, author={Donald E. Knuth}, title={The {\TeX}book}, publisher=aw, address={Reading, MA}, year=1984}
@book{ct, author={Donald E. Knuth}, title={Computers and Typesetting}, publisher=aw, year=1984}
@article{notes, author={Knuth, Donald E.}, title={Two notes on notation}, journal={Monthly}, volume=99, number=5, pages={403--422}, year=1992, month=may}
@article{turing, author={Alan M. Turing}, title={On Numbers}, journal={Proceedings}, year=1936, volume=42, pages={230-265}}
@incollection{heide, author={M{\"u}ller, J{\"o}rg and von der Heide, Anna}, title={Formulare}, booktitle={Handbuch}, editor={Peter Schm{\'i}dt}, publisher={Hanser}, year=2011, pages={12--47}, edition={2}}
@techreport{who, author={{World Health Organization}}, title={Status}, institution={WHO}, year=2018}
"#;

fn style(name: &str) -> csl::Style {
    let source = STYLES.iter().find(|(n, _)| *n == name).unwrap().1;
    csl::parse(source).unwrap()
}

fn works() -> Vec<Work> {
    import::bibtex(SOURCES, false, &mut Vec::new()).unwrap()
}

/// Cites works by their keys, joined by spaces.
fn cited(style: &csl::Style, lang: &str, region: Option<&str>, cites: &[&str]) -> Written {
    let works = works();
    let list: Vec<Citation> = cites
        .iter()
        .enumerate()
        .map(|(i, keys)| Citation {
            items: keys
                .split(' ')
                .map(|k| {
                    let (key, at) = k.split_once('@').map_or((k, None), |(k, l)| (k, Some(l)));
                    Item {
                        work: works.iter().position(|w| w.key == key).unwrap(),
                        locator: at.map(|l| ("page".into(), l.into())),
                        ..Item::default()
                    }
                })
                .collect(),
            note: style.notes.then_some(i + 1),
            show: Show::Normal,
        })
        .collect();
    let lang = Language::new(style, lang, region);
    write(style, &lang, &works, &list, false, None).unwrap()
}

fn texts(w: &Written) -> Vec<String> {
    w.citations.iter().map(|c| text_of(c)).collect()
}

fn entries(w: &Written) -> Vec<String> {
    w.entries
        .iter()
        .map(|e| format!("{}{}", text_of(&e.first), text_of(&e.runs)).replace('\u{a0}', " "))
        .collect()
}

#[test]
fn bibtex_is_read() {
    let works = import::bibtex(
        r#"@comment{ignored} text between entries
        @string(p = "Press")
        @preamble{"\newcommand{\x}{y}"}
        @Book(one, title = "A " # p # { of }, Author = "Last, Jr, First and others and d'Arc, Jeanne",
          year = 1999, note={50\% \& more --- {\ss} \'{e} \"o \c{c} \v{s} $x^2$})
        @misc{two, title={x}, date={2020-03/2021}, url={http://a.b/c_d~e}}"#,
        false,
        &mut Vec::new(),
    )
    .unwrap();
    assert_eq!(works.len(), 2);
    let one = &works[0];
    assert_eq!(one.key, "one");
    assert_eq!(one.text("title"), Some("A Press of"));
    let authors = &one.names["author"];
    assert_eq!(authors[0].family, "Last");
    assert_eq!(authors[0].suffix, "Jr");
    assert_eq!(authors[0].given, "First");
    let note = medu::bib::text::bare(one.text("note").unwrap());
    assert!(note.contains("50% & more — ß é ö ç š"), "{note}");
    assert_eq!(works[1].text("URL"), Some("http://a.b/c_d~e"));
    let issued = &works[1].dates["issued"];
    assert!(format!("{issued:?}").contains("2021"), "{issued:?}");
}

#[test]
fn broken_bibtex_is_told_where() {
    for text in [
        "@book{a, title={open",
        "@book{a, title=unknown, }",
        "@book",
        "@book{a title={x}}",
        "@book{a, title={x} year=3}",
    ] {
        match import::bibtex(text, false, &mut Vec::new()) {
            Err(e) => assert!(e.contains("line"), "{text}: {e}"),
            Ok(works) => assert!(works.len() <= 1, "{text}"),
        }
    }
}

#[test]
fn names_are_split() {
    let one = |s: &str| {
        let w = import::bibtex(
            &format!("@book{{a, author={{{s}}}}}"),
            false,
            &mut Vec::new(),
        )
        .unwrap();
        let p = w[0].names["author"][0].clone();
        [p.given, p.particle, p.family, p.suffix].join("|")
    };
    assert_eq!(one("Ludwig van Beethoven"), "Ludwig|van|Beethoven|");
    assert_eq!(one("von der Heide, Anna"), "Anna|von der|Heide|");
    assert_eq!(one("{Barnes and Noble}"), "||Barnes and Noble|");
    assert_eq!(one("King, Jr., Martin Luther"), "Martin Luther||King|Jr.");
    assert_eq!(one("Plato"), "||Plato|");
}

#[test]
fn own_styles_cite() {
    let cites = ["tex@12-14", "ct tex notes turing", "heide", "who"];
    let w = cited(&style("numeric"), "en", Some("GB"), &cites);
    assert_eq!(
        texts(&w),
        ["[1, pp.\u{a0}12–14]", "[1–4]", "[5]", "[6]"],
        "{w:?}"
    );
    assert_eq!(
        entries(&w)[0],
        "[1]D. E. Knuth. The TeXbook. Reading, MA: Addison-Wesley, 1984."
    );
    let w = cited(&style("author-date"), "de", None, &cites);
    assert_eq!(
        texts(&w),
        [
            "(Knuth, 1984b, S.\u{a0}12–14)",
            "(Knuth, 1984a, 1984b, 1992; Turing, 1936)",
            "(Müller und von der Heide, 2011)",
            "(World Health Organization, 2018)"
        ]
    );
    assert_eq!(
        entries(&w)[3],
        "Müller, J. und von der Heide, A. (2011). „Formulare“. In P. Schmídt (Hrsg.), Handbuch, 2. Aufl., S. 12–47. Hanser."
    );
    let w = cited(&style("alphanumeric"), "en", None, &cites);
    assert_eq!(
        texts(&w),
        [
            "[Knu84b, p.\u{a0}12–14]".replace("p.", "pp."),
            "[Knu84a, Knu84b, Knu92, Tur36]".into(),
            "[MH11]".into(),
            "[Wor18]".into()
        ]
    );
}

#[test]
fn notes_say_ibid_only_for_the_note_before() {
    let notes = style("notes");
    let w = cited(
        &notes,
        "de",
        None,
        &["tex", "tex", "tex@5", "turing tex", "tex", "turing"],
    );
    let t = texts(&w);
    assert_eq!(
        t[0],
        "Donald E. Knuth, The TeXbook, Reading, MA: Addison-Wesley, 1984."
    );
    assert_eq!(t[1], "Ebd.");
    assert_eq!(t[2], "Ebd., S.\u{a0}5.");
    assert_eq!(t[4], "Knuth, The TeXbook.");
    assert_eq!(t[5], "Turing, „On Numbers“.");
}

#[test]
fn names_in_the_text_are_no_notes() {
    let notes = style("notes");
    let works = works();
    let cite = |work, note, show| Citation {
        items: vec![Item {
            work,
            ..Item::default()
        }],
        note,
        show,
    };
    let list = [
        cite(0, Some(1), Show::Normal),
        cite(3, None, Show::Author),
        cite(3, Some(2), Show::Normal),
        cite(3, Some(3), Show::Normal),
    ];
    let lang = Language::new(&notes, "en", None);
    let w = write(&notes, &lang, &works, &list, false, None).unwrap();
    let t = texts(&w);
    assert_eq!(t[1], "Turing");
    assert!(t[2].starts_with("Alan M. Turing, "), "{t:?}");
    assert_eq!(t[3], "Ibid.");
}

/// A small style around a layout for citations and one for the list.
fn small(head: &str, citation: &str, list: &str) -> String {
    format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text"><info><title>T</title></info>{head}
        <citation{citation}</citation><bibliography{list}</bibliography></style>"#
    )
}

#[test]
fn the_same_author_is_replaced() {
    let source = small(
        "",
        r#"><layout><text variable="title"/></layout>"#,
        r#" subsequent-author-substitute="———"><sort><key variable="author"/><key variable="issued"/><key variable="title"/></sort><layout suffix="."><group delimiter=". "><names variable="author"><name name-as-sort-order="first"/></names><text variable="title"/></group></layout>"#,
    );
    let style = csl::parse(&source).unwrap();
    let w = cited(&style, "en", None, &["tex", "ct", "turing"]);
    assert_eq!(
        entries(&w),
        [
            "Knuth, Donald E. Computers and Typesetting.",
            "———. The TeXbook.",
            "Turing, Alan M. On Numbers."
        ]
    );
}

#[test]
fn broken_styles_are_refused() {
    for (source, says) in [
        ("", ""),
        ("<style/>", ""),
        ("<a><b></a>", ""),
        ("<!DOCTYPE a [<!ENTITY x \"y\">]><style>&x;</style>", ""),
        (
            r#"<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text"><info/></style>"#,
            "cited",
        ),
        (
            &small(
                r#"<macro name="a"><text macro="b"/></macro><macro name="b"><text macro="a"/></macro>"#,
                r#"><layout><text macro="a"/></layout>"#,
                r#"><layout><text macro="b"/></layout>"#,
            ),
            "macro",
        ),
        (
            &small(
                "",
                r#"><layout><text macro="none"/></layout>"#,
                "><layout/>",
            ),
            "none",
        ),
    ] {
        let e = csl::parse(source).expect_err(source);
        assert!(e.contains(says), "{e}");
    }
}

#[test]
fn macros_that_grow_without_end_stop() {
    use std::fmt::Write;
    let mut head = r#"<macro name="m0"><text variable="title"/></macro>"#.to_owned();
    for i in 1..50 {
        let p = i - 1;
        let _ = write!(
            head,
            r#"<macro name="m{i}"><text macro="m{p}"/><text macro="m{p}"/></macro>"#
        );
    }
    let source = small(
        &head,
        r#"><layout><text macro="m49"/></layout>"#,
        "><layout/>",
    );
    let started = Instant::now();
    if let Ok(style) = csl::parse(&source) {
        let works = works();
        let list = [Citation {
            items: vec![Item::default()],
            ..Citation::default()
        }];
        let lang = Language::new(&style, "en", None);
        let e = write(&style, &lang, &works, &list, false, None).unwrap_err();
        assert!(e.contains("work"), "{e}");
    }
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn many_works_alike_are_told_apart_in_time() {
    use std::fmt::Write;
    let mut text = String::new();
    for i in 0..3000 {
        let _ = writeln!(
            text,
            "@book{{k{i}, author={{Ann Alike and Bea Alike and Cy Alike and Dee Alike}}, title={{T {i}}}, year=2000}}"
        );
    }
    let works = import::bibtex(&text, false, &mut Vec::new()).unwrap();
    for (name, _) in STYLES {
        let style = style(name);
        let lang = Language::new(&style, "en", None);
        let list: Vec<Citation> = (0..3000)
            .map(|work| Citation {
                items: vec![Item {
                    work,
                    ..Item::default()
                }],
                note: Some(work),
                show: Show::Normal,
            })
            .collect();
        let started = Instant::now();
        match write(&style, &lang, &works, &list, true, None) {
            Ok(w) => {
                assert_eq!(w.entries.len(), 3000);
                if *name == "author-date" {
                    let mut all = texts(&w);
                    all.sort();
                    all.dedup();
                    assert_eq!(all.len(), 3000);
                }
            }
            Err(e) => panic!("{name}: {e}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(25),
            "{name}: {:?}",
            started.elapsed()
        );
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }
}

/// Changes a text at a few places: pieces taken out, doubled or swapped for
/// others.
fn changed(text: &str, bits: &[&str], r: &mut Random) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for _ in 0..=r.next(4) {
        let at = r.next(chars.len());
        let len = r.next(30).min(chars.len() - at);
        match r.next(4) {
            0 => drop(chars.drain(at..at + len)),
            1 => {
                let piece: Vec<char> = chars[at..at + len].to_vec();
                chars.splice(at..at, piece);
            }
            2 => {
                chars.splice(at..at + len.min(3), bits[r.next(bits.len())].chars());
            }
            _ => {
                let to = r.next(chars.len());
                chars.swap(at, to);
            }
        }
        if chars.is_empty() {
            break;
        }
    }
    chars.into_iter().collect()
}

fn write_all(style: &csl::Style, works: &[Work], lang: &str) {
    let shows = [
        Show::Normal,
        Show::Prose,
        Show::Author,
        Show::Year,
        Show::Full,
        Show::Nothing,
    ];
    let list: Vec<Citation> = shows
        .iter()
        .enumerate()
        .map(|(i, &show)| Citation {
            items: (0..works.len().min(4))
                .map(|w| Item {
                    work: (w + i / 2) % works.len(),
                    locator: (w == 1).then(|| ("chapter".into(), "3-ü–IV".into())),
                    prefix: "x".repeat(w % 2),
                    suffix: String::new(),
                })
                .collect(),
            note: Some(i),
            show,
        })
        .collect();
    let lang = Language::new(style, lang, None);
    let _ = write(style, &lang, works, &list, true, None);
}

#[test]
fn odd_sources_do_no_harm() {
    let bits = [
        "{",
        "}",
        "\"",
        "\\",
        "@",
        "#",
        ",",
        "=",
        "$",
        "{\\\"",
        "\\'",
        " and ",
        "--",
        "/",
        "~",
        "0000",
        "99999999999",
        "\u{202e}",
        "ß",
        "\u{0}",
        "\u{1}",
        "\u{2}",
        "%",
        "(",
        ")",
        "\n",
        "\u{301}",
        "😀",
        "-",
        "20",
        "..",
        "?",
    ];
    let styles: Vec<csl::Style> = STYLES.iter().map(|(n, _)| style(n)).collect();
    let mut r = Random(0x1234_5678_9abc_def1);
    for i in 0..3000 {
        let text = changed(SOURCES, &bits, &mut r);
        if let Ok(works) = import::bibtex(&text, i % 2 == 0, &mut Vec::new()) {
            write_all(
                &styles[i % styles.len()],
                &works,
                ["en", "de", "fr", "xx"][i / 4 % 4],
            );
        }
    }
}

#[test]
fn odd_styles_do_no_harm() {
    let bits = [
        "<text variable=\"title\"/>",
        "<group>",
        "</group>",
        "\"",
        "<",
        ">",
        "&",
        "name=\"0\"",
        "macro=\"who\"",
        "99999999999",
        "-1",
        "ü",
        "all",
        "et-al-min=\"1\" et-al-use-first=\"0\"",
        "year",
        "ibid",
        "<names variable=\"author\"/>",
        "issued",
        "both",
        "\u{1}",
    ];
    let works = works();
    let mut r = Random(0x0fed_cba9_8765_4321);
    let mut read = 0;
    for i in 0..4000 {
        let source = changed(STYLES[i % STYLES.len()].1, &bits, &mut r);
        if let Ok(style) = csl::parse(&source) {
            read += 1;
            write_all(&style, &works, ["en", "de"][i % 2]);
        }
    }
    assert!(read > 200, "{read}");
}

#[test]
fn odd_dates_names_and_numbers_do_no_harm() {
    let values = [
        json!(null),
        json!(-5),
        json!(1e300),
        json!(""),
        json!(" "),
        json!("\u{301}"),
        json!([]),
        json!({}),
        json!([[1, 2, 3, 4]]),
        json!({ "date-parts": [[99999999999_i64, -1, 99]] }),
        json!({ "date-parts": [["-44", "3", "15"], [2020]] }),
        json!({ "raw": "2020-02-30/.." }),
        json!({ "literal": "c. \u{202e}1900" }),
        json!([{ "family": "" }, { "given": " " }, { "literal": "von" }]),
        json!([{ "family": "von der" }, { "family": "von  Ä", "given": "-. ." }]),
        json!("IIII–MMMMMMMM & 1,2 and-"),
        json!("<i><b></i>x</b><sup>"),
    ];
    let mut r = Random(77);
    for key in import::TEXTS
        .iter()
        .chain(import::NAMES)
        .chain(import::DATES)
    {
        for v in &values {
            let mut work =
                json!({ "key": "a", "type": import::KINDS[r.next(import::KINDS.len())] });
            work[*key] = v.clone();
            let text = json!([work]).to_string();
            if let Ok(works) = import::file(text.as_bytes(), false, &mut Vec::new()) {
                for (name, _) in STYLES {
                    write_all(&style(name), &works, "en");
                }
            }
        }
    }
}

// -- In documents ------------------------------------------------------------

fn document(content: Value) -> String {
    json!({
        "medu": 1,
        "info": { "title": "T", "date": "2026-01-31" },
        "page": { "width": "400pt", "height": "600pt", "margin": "20pt" },
        "content": content
    })
    .to_string()
}

fn layout(json: &str, files: &Files) -> Result<Layout, Error> {
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).unwrap_or_else(|e| panic!("{e}\n{json:.600}"));
    medu::layout_with_files(&doc, &FontBook::new(), files, &limits)
}

/// The text of the pages, without the marks for lines.
fn shown(layout: &Layout) -> String {
    fn visit(frame: &Frame, out: &mut String) {
        for (_, item) in &frame.items {
            match item {
                Part::Text(run) => out.push_str(&run.text),
                Part::Group(g) => visit(&g.frame, out),
                _ => {}
            }
        }
    }
    let mut out = String::new();
    for page in &layout.pages {
        visit(&page.frame, &mut out);
    }
    out.replace(['\u{2060}', '\u{200b}'], "")
        .replace('\u{a0}', " ")
}

fn list(style: &str) -> Value {
    json!({ "type": "bibliography", "sources": SOURCES, "citation_style": style, "title": "List" })
}

fn cite(to: &str) -> Value {
    json!({ "type": "cite", "to": to })
}

#[test]
fn citations_stand_everywhere() {
    let doc = document(json!([
        { "type": "heading", "text": ["About ", cite("tex")] },
        ["In a line ", cite("ct"), { "type": "footnote", "content": ["note ", cite("notes")] }],
        { "type": "table", "columns": 2, "rows": [["cell", [["x ", cite("turing")]]]] },
        { "type": "figure", "content": "body", "caption": ["caption ", cite("heide")] },
        { "type": "list", "items": [[["item ", cite("who")]]] },
        list("numeric")
    ]));
    let layout = layout(&doc, &Files::new()).unwrap();
    let text = shown(&layout);
    for part in [
        "About [1]",
        "In a line [2]",
        "note [3]",
        "x [4]",
        "caption [5]",
        "item [6]",
        "[6]World",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
}

#[test]
fn notes_number_with_footnotes() {
    let doc = document(json!([
        ["One ", cite("tex"), " two ", { "type": "footnote", "content": ["own ", cite("tex")] },
         " three ", cite("turing"), "."],
        list("notes")
    ]));
    let text = shown(&layout(&doc, &Files::new()).unwrap());
    assert!(text.contains("One1 two2 three3."), "{text}");
    assert!(text.contains("1Donald E. Knuth, The TeXbook"), "{text}");
    assert!(text.contains("2own "), "{text}");
    assert!(text.contains("3Alan M. Turing"), "{text}");
}

#[test]
fn wrong_keys_are_told() {
    let doc = document(json!([["a ", cite("texx"), " b"], list("numeric")]));
    let layout = layout(&doc, &Files::new()).unwrap();
    assert!(
        layout
            .warnings
            .iter()
            .any(|n| n.contains("\"texx\"") && n.contains("\"tex\"")),
        "{:?}",
        layout.warnings
    );
    assert!(shown(&layout).contains("texx??"));
}

#[test]
fn styles_and_sources_come_from_files() {
    let mut files = Files::new();
    files.insert("a.bib", SOURCES.as_bytes().to_vec());
    files.insert(
        "b.json",
        br#"[{"id":"j","type":"book","title":"From JSON","author":[{"family":"Doe","given":"Jo"}],"issued":{"date-parts":[[2001]]}}]"#.to_vec(),
    );
    files.insert(
        "s.csl",
        small(
            "",
            r#"><layout prefix="«" suffix="»"><text variable="title"/></layout>"#,
            r#"><layout><text variable="title" suffix="!"/></layout>"#,
        )
        .into_bytes(),
    );
    let doc = |style: &str, source: &str| {
        document(json!([
            ["x ", cite("j")],
            { "type": "bibliography", "sources": ["a.bib", source], "citation_style": style }
        ]))
    };
    let text = shown(&layout(&doc("s.csl", "b.json"), &files).unwrap());
    assert!(
        text.contains("x «From JSON»") && text.contains("From JSON!"),
        "{text}"
    );
    for (style, source, says) in [
        ("nummeric", "b.json", "numeric"),
        ("none.csl", "b.json", "none.csl"),
        ("a.bib", "b.json", "a.bib"),
        ("s.csl", "c.json", "c.json"),
        ("s.csl", "s.csl", "s.csl"),
    ] {
        let e = layout(&doc(style, source), &files).unwrap_err().to_string();
        assert!(e.contains(says), "{style} {source}: {e}");
    }
}

#[test]
fn only_what_is_cited_is_listed() {
    let one = |all: bool| {
        let mut l = list("numeric");
        l["all"] = json!(all);
        let hidden = json!({ "type": "cite", "to": "who", "show": "none" });
        shown(&layout(&document(json!([["a", hidden], l])), &Files::new()).unwrap())
    };
    assert!(one(false).contains("World") && !one(false).contains("Turing"));
    assert!(one(true).contains("Turing"));
}

#[test]
fn a_pdf_comes_out() {
    for (name, _) in STYLES {
        let doc = document(json!([["a ", cite("tex"), cite("heide")], list(name)]));
        let pdf = medu::render_pdf(&doc, &FontBook::new(), &Limits::default()).unwrap();
        assert!(pdf.pdf.starts_with(b"%PDF"));
        assert!(pdf.warnings.is_empty(), "{name}: {:?}", pdf.warnings);
    }
}

// -- What a review found -----------------------------------------------------

fn bib(text: &str) -> Vec<Work> {
    import::bibtex(text, false, &mut Vec::new()).unwrap()
}

/// All works cited together, and the list, in a style.
fn all_of(works: &[Work], style: &csl::Style, lang: &str, show: Show) -> (String, Vec<String>) {
    let list = [Citation {
        items: (0..works.len())
            .map(|work| Item {
                work,
                ..Item::default()
            })
            .collect(),
        note: None,
        show,
    }];
    let lang = Language::new(style, lang, None);
    let w = write(style, &lang, works, &list, true, None).unwrap();
    (text_of(&w.citations[0]).replace('\u{a0}', " "), entries(&w))
}

fn listed(text: &str) -> String {
    all_of(&bib(text), &style("author-date"), "en", Show::Normal).1[0].clone()
}

#[test]
fn editions_chapters_and_parts() {
    for (edition, says) in [
        ("2nd", "2nd ed."),
        ("Second", "2nd ed."),
        ("{3}", "3rd ed."),
        ("Revised", "Revised"),
    ] {
        let text = listed(&format!(
            "@book{{a, author={{A. Bo}}, title={{T}}, edition={{{edition}}}, year=2000}}"
        ));
        assert!(text.contains(&format!("T. {says}")), "{edition}: {text}");
    }
    let text = listed(
        "@inbook{a, author={A. Bo}, title={The book}, chapter=7, pages={3--9}, year=2000, volume=5}",
    );
    assert_eq!(text, "Bo, A. (2000). The book. Vol. 5, chap. 7, pp. 3–9.");
    let text = listed(
        "@misc{a, author={A. Bo}, title={T}, year=2020, eprint={2001.1}, archiveprefix={arXiv}}",
    );
    assert!(text.contains(" arXiv:2001.1."), "{text}");
    // Fields come from the book around, and from entries that are only data.
    let works = bib(r"
        @xdata{place, location={Bonn}}
        @xdata{press, publisher={Press}, xdata={place}}
        @proceedings{p, title={Talks}, subtitle={All of them}, year=1999, xdata={press}, editor={Ed Itor}}
        @inproceedings{t, author={A. Bo}, title={One}, crossref={p}, pages={5-8}}");
    let t = works.iter().find(|w| w.key == "t").unwrap();
    assert_eq!(t.text("container-title"), Some("Talks: All of them"));
    assert_eq!(t.text("publisher"), Some("Press"));
    assert_eq!(t.text("publisher-place"), Some("Bonn"));
    assert_eq!(t.text("page-first"), Some("5"));
}

#[test]
fn others_are_not_lost() {
    let works = bib("@book{a, author={Ann Bo and Cy Do and others}, title={T}, year=2000}");
    let (cited, list) = all_of(&works, &style("author-date"), "en", Show::Normal);
    assert_eq!(cited, "(Bo et al., 2000)");
    assert_eq!(list[0], "Bo, A., Do, C., et al. (2000). T.");
    let (cited, _) = all_of(&works, &style("alphanumeric"), "en", Show::Normal);
    assert_eq!(cited, "[Bo+00]");
}

#[test]
fn works_without_a_year_are_told_apart() {
    let works = bib(
        "@book{a, author={Ann Bo}, title={T}} @book{b, author={Ann Bo}, title={U}}
         @book{c, author={Cy Do}, title={V}, year={in press}} @book{d, author={Cy Do}, title={W}, year={in press}}",
    );
    let (cited, list) = all_of(&works, &style("author-date"), "en", Show::Normal);
    assert_eq!(cited, "(Bo, n.d.-a, n.d.-b; Do, in press-a, in press-b)");
    assert!(list[0].starts_with("Bo, A. (n.d.-a). T"), "{list:?}");
}

#[test]
fn given_names_are_shown_as_far_as_needed() {
    let works = bib("
        @book{a, author={John Smith and Kim Do}, title={T}, year=2000}
        @book{b, author={Jane Smith and Kim Do}, title={U}, year=2000}
        @book{c, author={Adam Jones}, title={V}, year=2000}
        @book{d, author={Bea Jones}, title={W}, year=2000}
        @book{e, author={Bea Jones}, title={X}, year=1999}");
    let (cited, _) = all_of(&works, &style("author-date"), "en", Show::Normal);
    assert_eq!(
        cited,
        "(John Smith and Do, 2000; Jane Smith and Do, 2000; A. Jones, 2000; B. Jones, 2000; Jones, 1999)"
    );
    let with = |rule: &str| {
        let source = small(
            "",
            &format!(
                r#" disambiguate-add-givenname="true" givenname-disambiguation-rule="{rule}"><layout delimiter="; "><names variable="author"><name form="short" initialize-with=". "/></names></layout>"#
            ),
            r#"><layout><text variable="title"/></layout>"#,
        );
        all_of(&works, &csl::parse(&source).unwrap(), "en", Show::Normal).0
    };
    assert_eq!(
        with("all-names"),
        "John Smith, Do; Jane Smith, Do; A. Jones; B. Jones; B. Jones"
    );
    assert_eq!(
        with("all-names-with-initials"),
        "J. Smith, Do; J. Smith, Do; A. Jones; B. Jones; B. Jones"
    );
}

#[test]
fn letters_after_years_are_drawn_together() {
    use std::fmt::Write;
    let mut text = String::new();
    for i in 0..5 {
        let _ = write!(
            text,
            "@book{{k{i}, author={{Ann Bo}}, title={{T{i}}}, year=2000}}"
        );
    }
    text.push_str("@book{z, author={Cy Do}, title={T}, year=2001}");
    let works = bib(&text);
    let with = |collapse: &str, date: &str| {
        let source = small(
            "",
            &format!(
                r#" disambiguate-add-year-suffix="true" collapse="{collapse}" after-collapse-delimiter=" | "><layout delimiter="; "><group delimiter=" "><names variable="author"><name form="short"/></names>{date}</group></layout>"#
            ),
            r#"><layout><text variable="title"/></layout>"#,
        );
        all_of(&works, &csl::parse(&source).unwrap(), "en", Show::Normal).0
    };
    let plain = r#"<date variable="issued"><date-part name="year"/></date>"#;
    let own = r#"<group><date variable="issued"><date-part name="year"/></date><text variable="year-suffix"/></group>"#;
    for date in [plain, own] {
        assert_eq!(with("year-suffix", date), "Bo 2000a; b; c; d; e | Do 2001");
        assert_eq!(with("year-suffix-ranged", date), "Bo 2000a–e | Do 2001");
        assert_eq!(
            with("year", date),
            "Bo 2000a, 2000b, 2000c, 2000d, 2000e | Do 2001"
        );
    }
    // Numbers are drawn together as well.
    let source = small(
        "",
        r#" collapse="citation-number" after-collapse-delimiter="; "><layout delimiter=", "><text variable="citation-number"/></layout>"#,
        r#"><layout><text variable="title"/></layout>"#,
    );
    let numbers = csl::parse(&source).unwrap();
    let list = [
        Citation {
            items: vec![Item {
                work: 5,
                ..Item::default()
            }],
            ..Citation::default()
        },
        Citation {
            items: [5, 0, 1, 3]
                .map(|work| Item {
                    work,
                    ..Item::default()
                })
                .to_vec(),
            ..Citation::default()
        },
        Citation {
            items: [0, 1, 3, 2, 4]
                .map(|work| Item {
                    work,
                    ..Item::default()
                })
                .to_vec(),
            ..Citation::default()
        },
    ];
    let lang = Language::new(&numbers, "en", None);
    let w = write(&numbers, &lang, &works, &list, false, None).unwrap();
    assert_eq!(texts(&w), ["1", "1–4", "2–6"]);
}

#[test]
fn groups_choices_and_names() {
    let works = bib("@book{a, author={Ann Bo}, title={T}, year=2000, volume=3}
        @book{b, author={Ann Bo}, title={U}, year=2000}
        @book{c, author={Ann Bo and Cy Do}, title={V}, year=2000}");
    // What a choice gives is divided as the group says.
    let source = small(
        "",
        r#"><layout delimiter="; "><group delimiter="-"><choose><if variable="volume"><text variable="title"/><text variable="volume"/></if><else><text variable="title"/></else></choose><text value="x"/></group></layout>"#,
        r#" subsequent-author-substitute="—" RULE><sort><key variable="title"/></sort><layout><names variable="author" prefix="[" suffix="]"><name delimiter=", "/><label prefix=" (" suffix=")"/></names><text variable="title" prefix=" "/></layout>"#,
    );
    for (rule, third) in [
        ("complete-all", "[Ann Bo, Cy Do] V"),
        ("complete-each", "[Ann Bo, Cy Do] V"),
        ("partial-each", "[—, Cy Do] V"),
        ("partial-first", "[—, Cy Do] V"),
    ] {
        let source = source.replace(
            "RULE",
            &format!(r#"subsequent-author-substitute-rule="{rule}""#),
        );
        let (cited, list) = all_of(&works, &csl::parse(&source).unwrap(), "en", Show::Normal);
        assert_eq!(cited, "T-3-x; U-x; V-x");
        assert_eq!(list, ["[Ann Bo] T", "[—] U", third], "{rule}");
    }
    // A name in a sentence comes without what the style puts around it.
    let source = small(
        "",
        r#"><layout prefix="(" suffix=")" delimiter="; "><names variable="author" suffix=", "><name form="short"/></names><date variable="issued"><date-part name="year"/></date></layout>"#,
        r#"><layout><text variable="title"/></layout>"#,
    );
    let (cited, _) = all_of(
        &works[..1],
        &csl::parse(&source).unwrap(),
        "en",
        Show::Prose,
    );
    assert_eq!(cited, "Bo (2000)");
}

#[test]
fn particles_that_drop() {
    let mut notes = Vec::new();
    let works = import::file(
        br#"[{"id":"a","type":"book","title":"T","issued":2000,"author":[{"family":"Beethoven","given":"Ludwig","dropping-particle":"van"}]},
            {"id":"b","type":"book","title":"U","issued":2000,"author":[{"family":"Gogh","given":"Vincent","non-dropping-particle":"van"}]}]"#,
        false,
        &mut notes,
    )
    .unwrap();
    let (cited, list) = all_of(&works, &style("author-date"), "en", Show::Normal);
    assert_eq!(cited, "(Beethoven, 2000; van Gogh, 2000)");
    assert_eq!(list[0], "Beethoven, L. van (2000). T.");
    assert!(
        list.contains(&"van Gogh, V. (2000). U.".to_owned()),
        "{list:?}"
    );
}

#[test]
fn dates_and_spans() {
    let shown = |date: &str, lang: &str| {
        let works = bib(&format!("@book{{a, title={{T}}, date={{{date}}}}}"));
        let source = small(
            "",
            r#"><layout><date variable="issued" form="text"/></layout>"#,
            r#"><layout><text variable="title"/></layout>"#,
        );
        all_of(&works, &csl::parse(&source).unwrap(), lang, Show::Normal).0
    };
    for (date, en, de) in [
        ("2020-05-03/2020-05-05", "May 3–5, 2020", "3.–5. Mai 2020"),
        ("2020-05/2021", "May 2020–2021", "Mai 2020–2021"),
        ("2020/", "2020–", "2020–"),
        ("../2020", "–2020", "–2020"),
        ("-0043", "44 BC", "44 v. Chr."),
        ("0000", "1 BC", "1 v. Chr."),
        ("0800", "800 AD", "800 n. Chr."),
    ] {
        assert_eq!(shown(date, "en"), en, "{date}");
        assert_eq!(shown(date, "de"), de, "{date}");
    }
    // Months of BibTeX are words, so that a day may stand with them.
    for month in ["10 # \"~\" # jan", "jan # \"~10\"", "{10. Januar}"] {
        let works = bib(&format!(
            "@misc{{a, title={{T}}, year=2020, month={month}}}"
        ));
        let issued = works[0].dates["issued"].from;
        assert_eq!((issued.month, issued.day), (1, 10), "{month}");
    }
    let works = bib("@misc{a, title = jan # \" issue\"}");
    assert_eq!(works[0].text("title"), Some("January issue"));
}

#[test]
fn punctuation_moves_only_into_quotation_marks() {
    let source = small(
        "",
        r#"><layout suffix="."><group delimiter=", "><text variable="title"/><text variable="note" quotes="true"/></group></layout>"#,
        r#"><layout><text variable="title"/></layout>"#,
    );
    let style = csl::parse(&source).unwrap();
    let works = bib("@misc{a, title={The players’}, note={Songs}} ");
    let (cited, _) = all_of(&works, &style, "en", Show::Normal);
    assert_eq!(cited, "The players’, “Songs.”");
    let works = bib("@misc{a, title={The ``new' `one' of O'Neil}, note={Why?}} ");
    let (cited, _) = all_of(&works, &style, "en", Show::Normal);
    assert_eq!(cited, "The “new' ‘one’ of O'Neil, “Why?”");
}

#[test]
fn addresses_and_odd_fields() {
    let works = bib(
        r"@misc{Fa(1)/x, title={C:\}, url={https://a.b/\~{}me/c\_d\%20\textasciitilde e},
        note={See \url{http://x.y/~z_1} and \href{http://q.r}{the page}}, doi={10.1/a<b>#c}}",
    );
    assert_eq!(works[0].key, "Fa(1)/x");
    assert_eq!(works[0].text("title"), Some("C:\\"));
    assert_eq!(works[0].text("URL"), Some("https://a.b/~me/c_d%20~e"));
    let note = medu::bib::text::bare(works[0].text("note").unwrap());
    assert_eq!(note, "See http://x.y/~z_1 and the page");
    let style = style("author-date");
    let list = [Citation {
        items: vec![Item::default()],
        ..Citation::default()
    }];
    let lang = Language::new(&style, "en", None);
    let w = write(&style, &lang, &works, &list, false, None).unwrap();
    let link = w.entries[0].runs.iter().find_map(|r| r.look.link.clone());
    assert_eq!(link.as_deref(), Some("https://doi.org/10.1/a%3Cb%3E%23c"));
    // Control characters in a file never pass for marks.
    let works = bib("@misc{a, title={$\u{3}x\u{4}\\nix{}$}, eprint={a\u{1}b}}");
    assert!(
        works[0]
            .texts
            .values()
            .all(|t| !t.contains(['\u{3}', '\u{4}']))
    );
    assert_eq!(works[0].text("archive_location"), Some("ab"));
}

#[test]
fn messages_name_the_entry() {
    for (text, says) in [
        (
            "@book{one, title={x}\n\n@book{two, title={y}}",
            "line 1: the entry \"one\" is not closed",
        ),
        (
            "\n@book{my key, title={x}}",
            "line 2: a comma is missing after the key \"my\"",
        ),
        ("@book{title={x}}", "has no key"),
    ] {
        let e = import::bibtex(text, false, &mut Vec::new()).unwrap_err();
        assert!(e.contains(says), "{e}");
    }
    // One odd value does not take away the rest of a file.
    let mut notes = Vec::new();
    let works = import::file(
        br#"[{"id":"a","title":"T","issued":{"date-parts":[["soon"]]}},{"id":"b","title":"U"}]"#,
        false,
        &mut notes,
    )
    .unwrap();
    assert_eq!(works.len(), 2);
    assert!(
        notes.len() == 1 && notes[0].contains("date-parts"),
        "{notes:?}"
    );
    let long = format!("@misc{{a, title={{T}}, note={{{}}}}}", "x".repeat(70_000));
    let mut notes = Vec::new();
    let works = import::bibtex(&long, false, &mut notes).unwrap();
    assert!(works[0].text("note").is_none());
    assert!(notes[0].contains("\"note\""), "{notes:?}");
}

#[test]
fn words_of_the_standard_are_known() {
    let source = small("", "><layout><text value=\"x\"/></layout>", "><layout/>");
    let style = csl::parse(&source).unwrap();
    for lang in ["en", "de", "fr", "es", "it", "nl", "pt", "pl", "sv", "da"] {
        let lang = Language::new(&style, lang, None);
        for (name, form) in [
            ("long-ordinal-03", csl::Form::Long),
            ("op-cit", csl::Form::Long),
            ("preprint", csl::Form::Long),
            ("article-journal", csl::Form::Long),
            ("equation", csl::Form::Short),
            ("part-number", csl::Form::Short),
            ("chair", csl::Form::Verb),
            ("performer", csl::Form::Long),
        ] {
            assert!(lang.term(name, form, false).is_some(), "{name}");
        }
    }
    // Without a region English is that of the United States.
    let source = small(
        r#"<locale xml:lang="en-GB"><terms><term name="and">GB</term></terms></locale><locale xml:lang="en-US"><terms><term name="and">US</term><term name="page-range-delimiter">~</term></terms></locale>"#,
        r#"><layout><text variable="page"/></layout>"#,
        "><layout/>",
    );
    let style = csl::parse(&source).unwrap();
    let lang = Language::new(&style, "en", None);
    assert_eq!(
        lang.term("and", csl::Form::Long, false).as_deref(),
        Some("US")
    );
    let works = bib("@misc{a, title={T}, pages={3--5}}");
    assert_eq!(all_of(&works, &style, "en", Show::Normal).0, "3~5");
}

#[test]
fn huge_texts_and_lists_stop_in_time() {
    use std::fmt::Write;
    let one = [Citation {
        items: vec![Item::default()],
        ..Citation::default()
    }];
    let timed = |name: &str, f: &mut dyn FnMut()| {
        let started = Instant::now();
        f();
        assert!(
            started.elapsed() < Duration::from_secs(25),
            "{name}: {:?}",
            started.elapsed()
        );
    };
    // Macros that double a long text.
    let mut head = format!(
        r#"<macro name="m0"><text value="{}"/></macro>"#,
        "y".repeat(4000)
    );
    for i in 1..30 {
        let p = i - 1;
        let _ = write!(
            head,
            r#"<macro name="m{i}"><text macro="m{p}" font-style="italic" text-case="title"/><text macro="m{p}" prefix="{}"/></macro>"#,
            "p".repeat(4000)
        );
    }
    let doubling = small(
        &head,
        r#"><layout><text macro="m29"/></layout>"#,
        "><layout/>",
    );
    timed("doubling", &mut || {
        let style = csl::parse(&doubling).unwrap();
        let lang = Language::new(&style, "en", None);
        assert!(write(&style, &lang, &works(), &one, false, None).is_err());
    });
    // An attribute that is longer than any needs to be.
    let long = small(
        "",
        &format!(
            r#"><layout delimiter="{}"><text value="x"/></layout>"#,
            "d".repeat(5000)
        ),
        "><layout/>",
    );
    assert!(csl::parse(&long).unwrap_err().contains("too long"));
    // Texts of many marks, and very long names cited often.
    let mut text = format!("@misc{{m, title={{{}}}, year=2000}}", "{a}b".repeat(15_000));
    let names = vec!["N".repeat(60); 900].join(" and ");
    let _ = write!(
        text,
        "@misc{{n, author={{{names}}}, title={{T}}, year=2000}}"
    );
    let works = bib(&text);
    let list: Vec<Citation> = (0..1000)
        .map(|i| Citation {
            items: vec![Item {
                work: i % 2,
                ..Item::default()
            }],
            ..Citation::default()
        })
        .collect();
    for (name, _) in STYLES {
        timed(name, &mut || {
            let style = style(name);
            let lang = Language::new(&style, "en", None);
            let _ = write(&style, &lang, &works, &list, true, None);
        });
    }
    // Many works whose first authors are all the same are fine.
    let same: String = (0..70).map(|i| format!("Al Au{i} and ")).collect();
    let text: String = (0..3000)
        .map(|i| {
            format!(
                "@misc{{k{i}, author={{{same}Zed Z{}}}, title={{T{i}}}, year=2000}}\n",
                i / 2
            )
        })
        .collect();
    let works = bib(&text);
    timed("alike", &mut || {
        let (cited, list) = all_of(&works, &style("author-date"), "en", Show::Normal);
        assert_eq!(list.len(), 3000);
        assert!(cited.contains("Z1, 2000a, 2000b"), "{cited:.900}");
    });
    // The time limit holds for the literature as well.
    let style = style("author-date");
    let lang = Language::new(&style, "en", None);
    let e = write(&style, &lang, &works, &list, true, Some(Instant::now())).unwrap_err();
    assert!(e.contains("time limit"), "{e}");
}

#[test]
fn names_in_headings_stay_in_the_contents() {
    for style in ["author-date", "notes"] {
        let said = json!({ "type": "cite", "to": "turing", "show": "author" });
        let doc = document(json!([
            { "type": "outline" },
            { "type": "heading", "text": ["The work of ", said, " and others ", cite("tex")] },
            ["See ", { "type": "ref", "to": "works" }, "."],
            { "type": "bibliography", "sources": SOURCES, "citation_style": style, "title": "", "label": "works" }
        ]));
        let layout = layout(&doc, &Files::new()).unwrap();
        assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
        let text = shown(&layout);
        assert_eq!(
            text.matches("The work of Turing and others").count(),
            2,
            "{text}"
        );
        assert_eq!(
            layout.outline[0].title.trim(),
            "The work of Turing and others"
        );
        assert!(text.contains("See Bibliography."), "{text}");
    }
}

#[test]
fn sources_are_checked_without_a_layout() {
    let limits = Limits::default();
    let check = |content: Value| {
        let doc = medu::parse(&document(content), &limits).unwrap();
        medu::check_literature(&doc, &Files::new(), &limits)
    };
    let notes = check(json!([["a ", cite("texx")], list("numeric")]));
    assert!(
        notes.len() == 1 && notes[0].contains("did you mean \"tex\""),
        "{notes:?}"
    );
    assert!(check(json!([["a ", cite("tex")], list("numeric")])).is_empty());
    assert!(check(json!([["a ", cite("tex")]]))[0].contains("bibliography"));
    let hidden = document(json!([["a"], { "type": "hide", "content": [list("numeric")] }]));
    let layout = layout(&hidden, &Files::new()).unwrap();
    assert!(
        layout.warnings.iter().any(|w| w.contains("hidden")),
        "{:?}",
        layout.warnings
    );
}

#[test]
fn ordinals_follow_the_gender_of_what_is_counted() {
    let number = |variable: &str, form: &str| {
        format!(r#"<number variable="{variable}" form="{form}"/><text value=" "/>"#)
    };
    let list = format!(
        "><layout>{}{}{}{}</layout>",
        number("edition", "ordinal"),
        number("volume", "ordinal"),
        number("edition", "long-ordinal"),
        number("volume", "long-ordinal"),
    );
    let one = "@book{a, author={A. Bo}, title={T}, edition={1}, volume={1}}";
    let with = |head: &str, lang: &str, source: &str| {
        let style = small(head, r#"><layout><text variable="title"/></layout>"#, &list);
        let style = csl::parse(&style).unwrap();
        let (_, list) = all_of(&bib(source), &style, lang, Show::Normal);
        list[0].trim().to_owned()
    };
    assert_eq!(with("", "fr", one), "1ʳᵉ 1ᵉʳ première premier");
    assert_eq!(with("", "es", one), "1ª 1º primera primer");
    assert_eq!(with("", "it", one), "1ª 1º prima primo");
    assert_eq!(with("", "pt", one), "1ª 1º primeira primeiro");
    assert_eq!(with("", "pl", one), "1. 1. pierwsze pierwszy");
    assert_eq!(with("", "en", one), "1st 1st first first");
    assert_eq!(with("", "de", one), "1. 1. erste erste");
    // What the style says wins, with genders of its own.
    let own = r#"<locale xml:lang="fr"><terms>
        <term name="edition" gender="masculine">x</term>
        <term name="volume" gender="feminine">x</term>
        <term name="ordinal">e</term>
        <term name="ordinal-01" gender-form="feminine" match="whole-number">re</term>
        <term name="ordinal-01" gender-form="masculine" match="whole-number">er</term>
        <term name="long-ordinal-01" gender-form="masculine">PREMIER</term>
    </terms></locale>"#;
    assert_eq!(with(own, "fr", one), "1er 1re PREMIER première");
    let more = "@book{a, author={A. Bo}, title={T}, edition={21}, volume={11}}";
    assert_eq!(with(own, "fr", more), "21e 11e 21e 11e");
    // Each gender has its own digits.
    let each = r#"<locale><terms><term name="volume" gender="feminine">x</term><term name="ordinal">e</term>
        <term name="ordinal-01" gender-form="feminine" match="whole-number">F</term>
        <term name="ordinal-01" match="last-digit">N</term></terms></locale>"#;
    let many = "@book{a, author={A. Bo}, title={T}, edition={21}, volume={1}}";
    assert_eq!(with(each, "en", many), "21N 1F 21N first");
    // Without a word on the digits, the last one counts below ten.
    let plain = r#"<locale><terms><term name="ordinal">th</term>
        <term name="ordinal-01">st</term><term name="ordinal-11">th!</term></terms></locale>"#;
    assert_eq!(with(plain, "en", more), "21st 11th! 21st 11th!");
}

#[test]
fn a_style_may_refer_to_another() {
    let parent = small(
        "",
        r#"><layout prefix="«" suffix="»"><text variable="title"/></layout>"#,
        r#"><layout><number variable="volume" form="ordinal"/></layout>"#,
    );
    let child = r#"<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" default-locale="fr-FR">
        <info><title>C</title><link href="http://www.zotero.org/styles/parent" rel="independent-parent"/></info></style>"#;
    let doc = document(json!([["x ", cite("notes")],
        { "type": "bibliography", "sources": SOURCES, "citation_style": "child.csl", "title": "" }]));
    let mut files = Files::new();
    files.insert("child.csl", child.as_bytes().to_vec());
    let e = layout(&doc, &files).unwrap_err().to_string();
    assert!(e.contains("hand over \"parent.csl\" too"), "{e}");
    let parent = parent.into_bytes();
    files.insert("parent.csl", parent.clone());
    let text = shown(&layout(&doc, &files).unwrap());
    assert!(text.contains("«Two notes on notation»"), "{text}");
    // Its own language counts.
    assert!(text.contains("99ᵉ"), "{text}");
    // One that refers to itself comes to an end.
    files.insert("parent.csl", child.as_bytes().to_vec());
    let e = layout(&doc, &files).unwrap_err().to_string();
    assert!(e.contains("in a circle"), "{e}");
    // One may refer to one that refers on.
    let next = child.replace("styles/parent", "styles/last");
    files.insert("parent.csl", next.into_bytes());
    let e = layout(&doc, &files).unwrap_err().to_string();
    assert!(e.contains("hand over \"last.csl\" too"), "{e}");
    files.insert("last.csl", parent);
    let text = shown(&layout(&doc, &files).unwrap());
    assert!(
        text.contains("«Two notes on notation»") && text.contains("99ᵉ"),
        "{text}"
    );
}

/// Where each text stands.
fn placed(layout: &Layout) -> Vec<(String, f64, f64)> {
    fn visit(frame: &Frame, x: f64, y: f64, out: &mut Vec<(String, f64, f64)>) {
        for (at, item) in &frame.items {
            match item {
                Part::Text(run) => out.push((run.text.clone(), x + at.x, y + at.y)),
                Part::Group(g) => visit(&g.frame, x + at.x, y + at.y, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    visit(&layout.pages[0].frame, 0.0, 0.0, &mut out);
    out
}

#[test]
fn styles_say_how_far_entries_stand_apart() {
    let with = |list: &str, more: Value, setup: Value| {
        let source = small(
            "",
            r#"><layout><text variable="title"/></layout>"#,
            &format!(
                r#" {list}><sort><key variable="title"/></sort><layout><text value="[8]"/><text variable="title"/></layout>"#
            ),
        );
        let mut files = Files::new();
        files.insert("s.csl", source.into_bytes());
        let mut entry = json!({ "type": "bibliography", "sources": SOURCES, "all": true,
            "citation_style": "s.csl", "title": "" });
        entry
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let mut doc = json!({ "medu": 1, "content": ["Start", entry] });
        doc.as_object_mut()
            .unwrap()
            .extend(setup.as_object().unwrap().clone());
        let laid = layout(&doc.to_string(), &files).unwrap();
        let all = placed(&laid);
        let find = |t: &str| all.iter().find(|(s, ..)| s.contains(t)).unwrap().clone();
        let step = find("Formulare").2 - find("Computers").2;
        (step, find("[8]").1, find("Computers").1, find("Start").1)
    };
    let none = json!({});
    let usual = with("", none.clone(), none.clone()).0;
    let near = with(r#"entry-spacing="0""#, none.clone(), none.clone()).0;
    let far = with(r#"entry-spacing="2""#, none.clone(), none.clone()).0;
    assert!(near < usual && usual < far, "{near} {usual} {far}");
    assert!((far - 3.0 * near).abs() < 0.5, "{near} {far}");
    let double = with(
        r#"entry-spacing="0" line-spacing="2""#,
        none.clone(),
        none.clone(),
    )
    .0;
    assert!((double - 2.0 * near).abs() < 0.5, "{near} {double}");
    // The document wins.
    let own = with(
        r#"entry-spacing="2""#,
        json!({ "spacing": "1pt" }),
        none.clone(),
    )
    .0;
    assert!(own < near);
    // Numbers in a column of their own, or beside the text if there is room.
    let (_, number, text, start) =
        with(r#"second-field-align="flush""#, none.clone(), none.clone());
    assert!((number - start).abs() < 0.1 && text > start + 10.0);
    let (_, number, text, start) =
        with(r#"second-field-align="margin""#, none.clone(), none.clone());
    assert!(
        (text - start).abs() < 0.1 && number < start - 10.0,
        "{number} {text} {start}"
    );
    let narrow = json!({ "page": { "margin": 10 } });
    let (_, number, _, start) = with(r#"second-field-align="margin""#, none, narrow);
    assert!((number - start).abs() < 0.1);
}
