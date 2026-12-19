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
    import::bibtex(SOURCES, false).unwrap()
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
    write(style, &lang, &works, &list, false).unwrap()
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
        match import::bibtex(text, false) {
            Err(e) => assert!(e.contains("line"), "{text}: {e}"),
            Ok(works) => assert!(works.len() <= 1, "{text}"),
        }
    }
}

#[test]
fn names_are_split() {
    let one = |s: &str| {
        let w = import::bibtex(&format!("@book{{a, author={{{s}}}}}"), false).unwrap();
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
    let w = write(&notes, &lang, &works, &list, false).unwrap();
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
        let e = write(&style, &lang, &works, &list, false).unwrap_err();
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
    let works = import::bibtex(&text, false).unwrap();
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
        match write(&style, &lang, &works, &list, true) {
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
    let _ = write(style, &lang, works, &list, true);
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
        if let Ok(works) = import::bibtex(&text, i % 2 == 0) {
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
            if let Ok(works) = import::file(text.as_bytes(), false) {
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
        { "type": "table", "columns": 2, "rows": [["cell", ["x ", cite("turing")]]] },
        { "type": "figure", "content": "body", "caption": ["caption ", cite("heide")] },
        { "type": "list", "items": [["item ", cite("who")]] },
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
