//! Formulas: what is read and refused, where things stand, and that odd
//! formulas do no harm.

use std::time::{Duration, Instant};

use medu::font::FontBook;
use medu::frame::{Frame, Item};
use medu::geom::{Point, Transform};
use medu::layout::pages::Layout;
use medu::{Error, Limits};
use serde_json::{Value, json};

fn document(content: Value) -> String {
    json!({
        "medu": 1,
        "info": { "title": "T", "date": "2026-01-31" },
        "page": { "width": "300pt", "height": "400pt", "margin": "20pt" },
        "content": content
    })
    .to_string()
}

fn layout_of(json: &str) -> Layout {
    let limits = Limits::default();
    let doc = medu::parse(json, &limits).unwrap_or_else(|e| panic!("{e}\n{json:.400}"));
    medu::layout(&doc, &FontBook::new(), &limits).unwrap_or_else(|e| panic!("{e}\n{json:.400}"))
}

/// A run of text: what it says, where it starts, its size and width.
#[derive(Debug, Clone)]
struct Run {
    text: String,
    at: Point,
    size: f64,
    width: f64,
}

fn runs(layout: &Layout) -> Vec<Run> {
    fn visit(frame: &Frame, ts: Transform, out: &mut Vec<Run>) {
        for (pos, item) in &frame.items {
            let here = ts.pre_concat(Transform::translate(pos.x, pos.y));
            match item {
                Item::Text(run) => out.push(Run {
                    text: run.text.clone(),
                    at: here.apply(Point::default()),
                    size: run.size,
                    width: run.width(),
                }),
                Item::Group(g) => visit(&g.frame, here.pre_concat(g.transform), out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for page in &layout.pages {
        visit(&page.frame, Transform::IDENTITY, &mut out);
    }
    out
}

fn equation(tex: &str) -> Vec<Run> {
    runs(&layout_of(&document(
        json!([{ "type": "equation", "tex": tex }]),
    )))
}

fn find<'a>(runs: &'a [Run], text: &str) -> &'a Run {
    let mut found = runs.iter().filter(|r| r.text == text);
    let one = found.next().unwrap_or_else(|| panic!("{text}: {runs:?}"));
    assert!(found.next().is_none(), "{text} twice: {runs:?}");
    one
}

/// What is wrong with a formula.
fn refused(tex: &str) -> String {
    let doc = document(json!([{ "type": "equation", "tex": tex }]));
    match medu::parse(&doc, &Limits::default()) {
        Err(Error::Invalid(list)) => {
            assert_eq!(list[0].path, "/content/0/tex", "{list:?}");
            format!(
                "{} {}",
                list[0].message,
                list[0].hint.clone().unwrap_or_default()
            )
        }
        other => panic!("{tex}: {:?}", other.map(|_| ())),
    }
}

#[test]
fn wrong_formulas_say_what_is_wrong() {
    for (tex, word) in [
        (r"\frak", "\\frak"),
        (r"\alhpa", "did you mean \\alpha?"),
        (r"\frac{a}", "\\frac"),
        (r"{a", "brace"),
        (r"a}", "}"),
        (r"\left( a", "\\right"),
        (r"a^b^c", "^"),
        (r"a_b_c", "_"),
        (r"\begin{pmatrix}a", "pmatrix"),
        (r"\begin{nothing}a\end{nothing}", "nothing"),
        (r"\begin{pmatrix}a\end{bmatrix}", "bmatrix"),
        (r"\newcommand{\x}{y}", "commands of their own"),
        (r"a \over b", "\\frac"),
        (r"a \label{x}", "label"),
        (r"100%", "\\%"),
        (r"\hspace{wide}", "width"),
        (r"\textcolor{nocolour}{x}", "colo"),
        ("\\", "backslash"),
        (&"{".repeat(60), "deep"),
        (&"x".repeat(100_001), "at most"),
    ] {
        let said = refused(tex);
        assert!(said.contains(word), "{tex:.40}: {said}");
    }
    let doc = document(json!([{ "type": "equation" }, [{ "type": "math", "tex": 5 }]]));
    assert!(medu::parse(&doc, &Limits::default()).is_err());
}

#[test]
fn exponents_and_indices_are_small_and_shifted() {
    let runs = equation("x_i^n");
    let (x, i, n) = (&runs[0], find(&runs, "𝑖"), find(&runs, "𝑛"));
    assert_eq!(x.text, "𝑥");
    assert!((i.size / x.size - 0.7).abs() < 0.01 && i.size == n.size);
    assert!(n.at.y < x.at.y - 3.0 && i.at.y > x.at.y + 1.0);
    // They stand above each other.
    assert!((i.at.x - n.at.x).abs() < 1.5);
    let runs = equation("2^{3^{4^5}}");
    let sizes: Vec<f64> = runs.iter().map(|r| r.size).collect();
    assert!(sizes[0] > sizes[1] && sizes[1] > sizes[2] && sizes[2] == sizes[3]);
}

#[test]
fn limits_are_beside_the_sum_only_in_a_line() {
    let block = equation(r"\sum_a^b");
    let (sum, a, b) = (find(&block, "∑"), find(&block, "𝑎"), find(&block, "𝑏"));
    assert!((a.at.x - sum.at.x).abs() < sum.width && (b.at.x - sum.at.x).abs() < sum.width);
    assert!(a.at.y > sum.at.y && b.at.y < sum.at.y);
    let line = runs(&layout_of(&document(
        json!([["x ", { "type": "math", "tex": r"\sum_a^b" }]]),
    )));
    let (sum, a) = (find(&line, "∑"), find(&line, "𝑎"));
    assert!(a.at.x >= sum.at.x + sum.width - 1.0);
    // An integral keeps them beside it, unless told otherwise.
    let beside = equation(r"\int_a");
    assert!(find(&beside, "𝑎").at.x > find(&beside, "∫").at.x + 2.0);
    let below = equation(r"\int\limits_a");
    assert!(find(&below, "𝑎").at.y > find(&beside, "𝑎").at.y);
}

#[test]
fn signs_have_the_space_they_need() {
    let gap = |tex: &str, l: &str, r: &str| {
        let runs = equation(tex);
        let (l, r) = (find(&runs, l), find(&runs, r));
        (r.at.x - l.at.x - l.width) / l.size
    };
    assert!((gap("1=2", "1", "=") - 5.0 / 18.0).abs() < 0.01);
    assert!((gap("1+2", "+", "2") - 2.0 / 9.0).abs() < 0.01);
    assert!((gap("1,2", ",", "2") - 1.0 / 6.0).abs() < 0.01);
    // A minus without anything before it belongs to what follows.
    assert!(gap("-1", "−", "1").abs() < 0.01);
    assert!(gap("3=-1", "−", "1").abs() < 0.01);
    assert!(gap("(1", "(", "1").abs() < 0.01);
    // In an exponent there is none.
    assert!(gap("x^{1+2}", "1", "+").abs() < 0.01);
    assert!(gap("{1}{2}", "1", "2").abs() < 0.01);
}

#[test]
fn brackets_grow_with_what_they_hold() {
    // A bracket made of parts is one run with many glyphs.
    let glyphs = |tex: &str| {
        let layout = layout_of(&document(json!([{ "type": "equation", "tex": tex }])));
        fn count(frame: &Frame, out: &mut Vec<(usize, u16)>) {
            for (_, item) in &frame.items {
                match item {
                    Item::Text(run) if run.text == "(" => {
                        out.push((run.glyphs.len(), run.glyphs[0].id));
                    }
                    Item::Group(g) => count(&g.frame, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        count(&layout.pages[0].frame, &mut out);
        out[0]
    };
    let small = glyphs("(x)");
    assert_eq!(glyphs(r"\left(x\right)"), small);
    let larger = glyphs(r"\left(\frac{1}{2}\right)");
    assert!(larger.0 == 1 && larger.1 != small.1);
    let rows = ["1"; 12].join(r"\\");
    let tall = glyphs(&format!(r"\begin{{pmatrix}}{rows}\end{{pmatrix}}"));
    assert!(tall.0 > 2, "{tall:?}");
}

#[test]
fn lines_are_aligned_at_their_signs() {
    let runs = equation(r"a+b+c &= 1 \\ d &= 2");
    let signs: Vec<&Run> = runs.iter().filter(|r| r.text == "=").collect();
    assert_eq!(signs.len(), 2);
    assert!((signs[0].at.x - signs[1].at.x).abs() < 0.01);
    assert!(signs[1].at.y > signs[0].at.y + 10.0);
}

#[test]
fn equations_are_numbered_and_referenced() {
    let layout = layout_of(&document(json!([
        { "type": "equation", "tex": "a=b" },
        { "type": "equation", "tex": "c=d", "label": "first" },
        { "type": "equation", "tex": "e=f", "numbering": "[A]" },
        { "type": "equation", "tex": "g=h", "label": "bare", "numbering": "none" },
        ["See ", { "type": "ref", "to": "first" }, "; ", { "type": "ref", "to": "bare" }],
        { "type": "equation", "tex": "i=j", "label": "named", "supplement": "Eq." },
        [{ "type": "ref", "to": "named" }]
    ])));
    let runs = runs(&layout);
    let (number, c) = (find(&runs, "(1)"), find(&runs, "𝑐"));
    // At the end of the line, on the baseline of the formula.
    assert!(
        (number.at.x + number.width - 280.0).abs() < 0.1,
        "{number:?}"
    );
    assert!((number.at.y - c.at.y).abs() < 0.1);
    find(&runs, "[B]");
    let all: String = runs.iter().map(|r| r.text.as_str()).collect();
    let all = all.replace('\u{a0}', " ");
    assert!(all.contains("See Equation 1; Equation"), "{all}");
    assert!(all.contains("Eq. 3"), "{all}");
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
}

#[test]
fn a_number_without_room_goes_below() {
    let wide = "a".repeat(42);
    let layout = layout_of(&document(
        json!([{ "type": "equation", "tex": wide, "numbering": "(1)" }, "AFTER"]),
    ));
    let runs = runs(&layout);
    let (number, after) = (find(&runs, "(1)"), find(&runs, "AFTER"));
    assert!(number.at.y > runs[0].at.y + 8.0 && number.at.y < after.at.y - 8.0);
    let too_wide = document(json!([{ "type": "equation", "tex": "a".repeat(90) }]));
    let layout = layout_of(&too_wide);
    assert!(layout.warnings.iter().any(|w| w.contains("wider")));
}

#[test]
fn a_formula_in_a_line_breaks_after_its_signs() {
    for (justify, breaks) in [(false, "simple"), (true, "optimized")] {
        let long: Vec<String> = (0..40).map(|i| format!("a_{{{i}}}")).collect();
        let doc = json!({
            "medu": 1, "justify": justify, "linebreaks": breaks,
            "page": { "width": "300pt", "height": "400pt", "margin": "20pt" },
            "content": [["Words before ", { "type": "math", "tex": long.join("+") }, ", and after."]]
        });
        let layout = layout_of(&doc.to_string());
        let runs = runs(&layout);
        assert_eq!(runs.iter().filter(|r| r.text == "𝑎").count(), 40);
        let mut lines: Vec<Vec<&Run>> = Vec::new();
        let body = runs.iter().filter(|r| r.size > 10.0);
        for run in body {
            assert!(run.at.x + run.width < 280.5, "{run:?}");
            match lines.last_mut() {
                Some(line) if (line[0].at.y - run.at.y).abs() < 1.0 => line.push(run),
                _ => lines.push(vec![run]),
            }
        }
        assert!(lines.len() >= 3);
        for pair in lines.windows(2) {
            assert_eq!(pair[0].last().expect("run").text, "+");
            // The space of the sign does not move the next line.
            assert!((pair[1][0].at.x - 20.0).abs() < 0.5, "{:?}", pair[1][0]);
        }
    }
}

#[test]
fn a_sign_after_a_formula_stays_with_it() {
    for before in 0..40 {
        let doc = document(json!([[
            "x ".repeat(before),
            "(",
            { "type": "math", "tex": "y" },
            "), z"
        ]]));
        let runs = runs(&layout_of(&doc));
        let y = find(&runs, "𝑦").at.y;
        for run in runs.iter().filter(|r| r.text.contains(['(', ')'])) {
            assert!((run.at.y - y).abs() < 0.1, "{before}: {runs:?}");
        }
    }
}

#[test]
fn formulas_are_described_and_fit_archives() {
    for standard in ["ua-1", "a-2a", "a-1b", "a-4"] {
        let doc = json!({
            "medu": 1, "info": { "title": "T", "date": "2026-01-31" },
            "pdf": { "standard": standard },
            "content": [
                { "type": "heading", "text": ["About ", { "type": "math", "tex": "E=mc^2" }] },
                { "type": "equation", "tex": r"\frac{a}{b}", "label": "x" },
                { "type": "equation", "tex": "x", "alt": "the unknown" }
            ]
        });
        let out = medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
            .unwrap_or_else(|e| panic!("{standard}: {e}"));
        let has = |words: &[u8]| out.pdf.windows(words.len()).any(|w| w == words);
        assert!(has(b"About E = mc^2") || standard == "a-1b", "{standard}");
        if standard != "a-1b" {
            assert!(has(b"(a/b)") && has(b"the unknown"), "{standard}");
        }
    }
}

#[test]
fn a_font_without_measures_is_not_used() {
    let layout = layout_of(&document(
        json!([{ "type": "equation", "tex": "x", "font": "Libertinus Serif" }]),
    ));
    assert!(layout.warnings.iter().any(|w| w.contains("no measures")));
    let doc = medu::parse(
        &document(json!([{ "type": "equation", "tex": "x" }])),
        &Limits::default(),
    )
    .expect("parse");
    let mut book = FontBook::empty();
    book.add(include_bytes!("../fonts/LibertinusSerif-Regular.otf").to_vec());
    let err = medu::layout(&doc, &book, &Limits::default()).expect_err("no font");
    assert!(err.to_string().contains("formulas"), "{err}");
}

/// Formulas put together at random are set or refused, quickly, and none
/// makes a page that cannot be written.
#[test]
fn odd_formulas_do_no_harm() {
    let parts = [
        "x",
        "1",
        "+",
        "=",
        "(",
        ")",
        "{",
        "}",
        "^",
        "_",
        "&",
        r"\\",
        "'",
        r"\frac",
        r"\sqrt",
        "[",
        "]",
        r"\left",
        r"\right",
        r"\middle",
        "|",
        r"\sum",
        r"\int",
        r"\hat",
        r"\widehat",
        r"\overline",
        r"\underbrace",
        r"\text",
        r"\mathbf",
        r"\limits",
        r"\,",
        r"\quad",
        r"\begin{pmatrix}",
        r"\end{pmatrix}",
        r"\begin{cases}",
        r"\end{cases}",
        r"\hline",
        r"\begin{array}{c|c}",
        r"\end{array}",
        r"\big",
        r"\Bigg",
        r"\xrightarrow",
        r"\cancel",
        r"\boxed",
        r"\phantom",
        r"\vphantom",
        r"\substack",
        r"\overset",
        r"\binom",
        r"\not",
        r"\hspace{-9999cm}",
        r"\hspace{1000000em}",
        r"\operatorname",
        "é",
        "中",
        "א",
        "\u{301}",
        "😀",
        " ",
        "$",
        "#",
        "%",
        "~",
        "\u{0}",
        "\n",
        r"\displaystyle",
        r"\scriptscriptstyle",
    ];
    let mut seed = 7u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % n
    };
    let started = Instant::now();
    let fonts = FontBook::new();
    let limits = Limits::default();
    let mut set = 0;
    for _ in 0..6000 {
        let count = 1 + next(12);
        let tex: String = (0..count)
            .map(|_| format!("{} ", parts[next(parts.len())]))
            .collect();
        let doc = document(json!([
            { "type": "equation", "tex": tex, "numbering": "(1)" },
            ["a ", { "type": "math", "tex": tex }, " b"]
        ]));
        if medu::parse(&doc, &limits).is_ok() {
            set += 1;
            medu::render_pdf(&doc, &fonts, &limits).unwrap_or_else(|e| panic!("{tex}: {e}"));
        }
    }
    assert!(set > 300, "{set}");
    assert!(
        started.elapsed() < Duration::from_secs(100),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn large_formulas_take_time_in_proportion() {
    let started = Instant::now();
    for tex in [
        "x+".repeat(40_000),
        "x_1^2".repeat(15_000),
        r"\frac12".repeat(12_000),
        format!("{}x{}", r"\sqrt{".repeat(39), "}".repeat(39)),
        format!("{}x{}", r"\left(".repeat(39), r"\right)".repeat(39)),
        "1&".repeat(40_000),
        r"1\\".repeat(30_000),
        format!(
            r"\left(\begin{{matrix}}{}\end{{matrix}}\right)",
            r"1\\".repeat(20_000)
        ),
    ] {
        let doc = document(json!([
            { "type": "equation", "tex": tex },
            [{ "type": "math", "tex": tex }]
        ]));
        // Either it is set, or a limit is named.
        if let Ok(doc) = medu::parse(&doc, &Limits::default())
            && let Err(e) = medu::layout(&doc, &FontBook::new(), &Limits::default())
        {
            let said = e.to_string();
            let limit = ["longer than", "too much room", "pages"];
            assert!(limit.iter().any(|l| said.contains(l)), "{tex:.20}: {said}");
        }
    }
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

/// What a formula says in plain characters.
fn said(tex: &str) -> String {
    medu::math::parse(tex)
        .unwrap_or_else(|e| panic!("{tex}: {e:?}"))
        .words
}

#[test]
fn words_say_the_same_as_the_signs() {
    for (tex, words) in [
        (r"A\not\perp B", "A not ⟂ B"),
        (r"a\not= b", "a ≠ b"),
        (r"1\frac{1}{2}", "1 1/2"),
        (r"\frac{11}{2}", "11/2"),
        (r"{a+b}^2", "(a + b)^2"),
        (r"(a+b)^2", "(a + b)^2"),
        (r"\left(a+b\right)^2", "(a + b)^2"),
        (r"\frac{a}{b}^2", "(a/b)^2"),
        (r"\sqrt[3]{x}", "root(3, x)"),
        (r"3\sqrt{x}", "3 √x"),
        (r"\sqrt{x+1}y", "√(x + 1) y"),
        ("x_{12}", "x_12"),
        ("x_1 2", "x_1 2"),
        (r"\sum_{i=1}^n i", "∑_(i = 1)^n i"),
        (r"\hat{x}=\bar{x}", "hat(x) = bar(x)"),
        (r"\overline{ab}", "overline(ab)"),
        (r"\underbrace{a+b}_{n}", "underbrace(a + b)_n"),
        (r"\cancel{x}", "cancel(x)"),
        ("f'(x)", "f′ (x)"),
        (r"\begin{pmatrix}1&2\\3&4\end{pmatrix}", "(1, 2; 3, 4)"),
    ] {
        assert_eq!(said(tex), words, "{tex}");
    }
}

#[test]
fn old_letter_commands_hold_to_the_end_of_the_group() {
    let same = |a: &str, b: &str| {
        let (a, b) = (
            medu::math::parse(a).expect(a),
            medu::math::parse(b).expect(b),
        );
        assert_eq!(a.words, b.words);
        assert_eq!(
            format!("{a:?}").matches("bold: true").count(),
            format!("{b:?}").matches("bold: true").count()
        );
        assert_eq!(
            format!("{a:?}").matches("Calligraphic").count(),
            format!("{b:?}").matches("Calligraphic").count()
        );
    };
    same(r"{\bf xyz}+a", r"\mathbf{xyz}+a");
    same(r"{\cal LM}+a", r"\mathcal{LM}+a");
    same(r"{\rm abc}+a", r"\mathrm{abc}+a");
}

#[test]
fn nothing_vanishes_after_a_new_line() {
    assert_eq!(said(r"a\\[1]b"), "a; [1]b");
    assert_eq!(said(r"a\\[2mm]b"), "a; b");
    let height = |tex: &str| {
        let doc = document(json!([{ "type": "equation", "tex": tex }, "end"]));
        find(&runs(&layout_of(&doc)), "end").at.y
    };
    let more = height(r"a\\[20pt]b") - height(r"a\\b");
    assert!((more - 20.0).abs() < 0.01, "{more}");
}

#[test]
fn places_in_brackets_are_read() {
    for tex in [
        r"\begin{aligned}[t]a&=b\end{aligned}",
        r"\begin{array}[b]{c}a\end{array}",
        r"\begin{gathered}[c]a\end{gathered}",
        r"\begin{pmatrix*}[r]a\end{pmatrix*}",
        r"\smash[b]{a}",
    ] {
        assert!(!said(tex).contains(['t', '[', 'r']), "{tex}: {}", said(tex));
    }
}

#[test]
fn messages_do_not_suggest_what_was_written() {
    for (tex, part) in [
        (r"a \hline b", "not possible at this place"),
        (r"x^\displaystyle y", "not possible at this place"),
        (r"\begin{aligned}\hline a\end{aligned}", "no lines between"),
        (r"\textsf{a}", "\\mathsf"),
    ] {
        let (message, hint) = medu::math::parse(tex).expect_err(tex);
        let all = format!("{message} {}", hint.unwrap_or_default());
        assert!(all.contains(part), "{tex}: {all}");
        assert!(!all.contains("did you mean"), "{tex}: {all}");
    }
    assert_eq!(said(r"\not{=}"), "≠");
}

#[test]
fn formulas_run_from_left_to_right_in_any_text() {
    for dir in ["rtl", "ltr"] {
        let layout = layout_of(&document(json!([
            { "type": "paragraph", "dir": dir,
              "text": ["שלום ", { "type": "math", "tex": "x-y=1" }, " שלום"] }
        ])));
        let runs = runs(&layout);
        let at = |t: &str| find(&runs, t).at.x;
        let order = [at("𝑥"), at("−"), at("𝑦"), at("="), at("1")];
        assert!(order.is_sorted(), "{dir}: {order:?}");
    }
}

#[test]
fn formulas_without_room_are_reported() {
    let long = vec!["a_{i}&=b"; 120].join(r"\\");
    let layout = layout_of(&document(json!([{ "type": "equation", "tex": long }])));
    assert!(
        layout
            .warnings
            .iter()
            .any(|w| w.contains("higher than its page"))
    );
    let wide = (0..90).map(|_| "a").collect::<Vec<_>>().join(",");
    let layout = layout_of(&document(json!([["x ", { "type": "math", "tex": wide }]])));
    assert!(
        layout
            .warnings
            .iter()
            .any(|w| w.contains("wider than its column"))
    );
}

#[test]
fn tall_formulas_in_lines_do_not_meet() {
    let tall = r"\underbrace{x}_{g}";
    let high = r"\overbrace{x}^{g}";
    let layout = layout_of(&document(json!([[
        "a ", { "type": "math", "tex": tall }, { "type": "linebreak" },
        "a ", { "type": "math", "tex": high }
    ]])));
    let runs = runs(&layout);
    let g: Vec<f64> = runs
        .iter()
        .filter(|r| r.text == "𝑔")
        .map(|r| r.at.y)
        .collect();
    assert_eq!(g.len(), 2);
    assert!(g[1] - g[0] > 5.0, "{g:?}");
}

#[test]
fn references_and_patterns_of_equations() {
    let layout = layout_of(&document(json!([
        { "type": "equation", "tex": "a", "label": "e", "numbering": "Gl. (I)" },
        { "type": "equation", "tex": "b", "label": "f", "numbering": "x" },
        [{ "type": "ref", "to": "e" }]
    ])));
    let all: String = runs(&layout).iter().map(|r| r.text.as_str()).collect();
    assert!(
        all.contains("Gl. (I)") && all.matches("(I)").count() == 2,
        "{all}"
    );
    assert!(
        layout
            .warnings
            .iter()
            .any(|w| w.contains("no sign that counts"))
    );
}

/// What is wrong with a document of one element.
fn problems(element: Value) -> String {
    match medu::parse(&document(json!([element])), &Limits::default()) {
        Err(Error::Invalid(list)) => list
            .iter()
            .map(|p| {
                let hint = p.hint.as_deref().unwrap_or_default();
                format!("{} {} {hint}\n", p.path, p.message)
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_formula_from_parts_is_that_of_latex() {
    for (parts, tex) in [
        (json!("a+b-c*d"), r"a+b-c*d"),
        (
            json!(["x", "=", { "type": "fraction", "above": "ab", "below": ["c", 2] }]),
            r"x=\frac{ab}{c2}",
        ),
        (
            json!({ "type": "root", "of": { "type": "scripts", "of": "x", "above": 2, "below": "i" }, "index": 3 }),
            r"\sqrt[3]{x^2_i}",
        ),
        (
            json!([{ "type": "scripts", "of": "∑", "below": "i=1", "above": "n" }, "i"]),
            r"\sum_{i=1}^n i",
        ),
        (
            json!({ "type": "fenced", "of": { "type": "fraction", "above": 1, "below": 2 }, "open": "[", "close": null }),
            r"\left[\frac12\right.",
        ),
        (
            json!({ "type": "matrix", "rows": [[1, 2], [3, 4]] }),
            r"\begin{pmatrix}1&2\\3&4\end{pmatrix}",
        ),
        (
            json!({ "type": "cases", "rows": [["x", { "type": "text", "text": "if so" }], [0, "y"]] }),
            r"\begin{cases}x&\text{if so}\\0&y\end{cases}",
        ),
        (
            json!({ "type": "lines", "rows": [["a", "=b"], ["", "=c"]] }),
            r"a&=b\\&=c",
        ),
        (
            json!([{ "type": "accent", "of": "x", "mark": "hat" }, { "type": "accent", "of": "ab", "mark": "overline" }]),
            r"\hat x\overline{ab}",
        ),
        (
            json!([{ "type": "styled", "of": ["R", { "type": "fraction", "above": "x", "below": "y" }], "letters": "double" }]),
            r"\mathbb{R}\frac{\mathbb x}{\mathbb y}",
        ),
        (
            json!([{ "type": "styled", "of": "v", "bold": true, "italic": false }, { "type": "cancel", "of": "x" }, { "type": "boxed", "of": "y" }]),
            r"\mathbf{v}\cancel{x}\boxed{y}",
        ),
        (
            json!({ "type": "fraction", "above": "n", "below": "k", "line": false, "brackets": true }),
            r"\binom{n}{k}",
        ),
        (
            json!([{ "type": "operator", "name": "sin" }, { "type": "tex", "tex": "\\frac{a}{b}" }]),
            r"\operatorname{sin}\frac{a}{b}",
        ),
    ] {
        let of = |element: Value| format!("{:?}", runs(&layout_of(&document(json!([element])))));
        let (ours, theirs) = (
            of(json!({ "type": "equation", "formula": parts })),
            of(json!({ "type": "equation", "tex": tex })),
        );
        assert_eq!(ours, theirs, "{tex}");
    }
}

#[test]
fn parts_of_a_formula_say_what_is_wrong() {
    for (element, path, word) in [
        (json!({ "type": "equation" }), "/content/0 ", "tex"),
        (
            json!({ "type": "math", "tex": "a", "formula": "b" }),
            "/content/0",
            "both",
        ),
        (
            json!({ "type": "equation", "formula": "x_1" }),
            "/content/0/formula",
            "scripts",
        ),
        (
            json!({ "type": "equation", "formula": [{ "type": "fraktion" }] }),
            "/content/0/formula/0/type",
            "fraction",
        ),
        (
            json!({ "type": "equation", "formula": { "type": "fraction", "above": 1 } }),
            "/content/0/formula",
            "below",
        ),
        (
            json!({ "type": "equation", "formula": { "type": "fenced", "of": "x", "open": "((" } }),
            "/content/0/formula/open",
            "bracket",
        ),
        (
            json!({ "type": "equation", "formula": { "type": "accent", "of": "x", "mark": "hut" } }),
            "/content/0/formula/mark",
            "hat",
        ),
        (
            json!({ "type": "equation", "formula": { "type": "tex", "tex": "\\frac" } }),
            "/content/0/formula/tex",
            "missing",
        ),
        (
            json!({ "type": "equation", "formula": true }),
            "/content/0/formula",
            "expected",
        ),
    ] {
        let got = problems(element);
        assert!(
            got.contains(path) && got.contains(word),
            "{path} {word}: {got}"
        );
    }
    let mut deep = json!("x");
    for _ in 0..60 {
        deep = json!([deep]);
    }
    assert!(problems(json!({ "type": "equation", "formula": deep })).contains("deeper"));
    // Nothing at all does no harm.
    for rows in [json!([]), json!([[]]), json!([[], ["x"]])] {
        for kind in ["lines", "matrix", "cases"] {
            layout_of(&document(json!([{
                "type": "equation", "number-lines": kind == "lines", "breakable": true,
                "formula": { "type": kind, "rows": rows }
            }])));
        }
    }
}

#[test]
fn lines_have_numbers_of_their_own() {
    let layout = layout_of(&document(json!([
        { "type": "equation", "number-lines": true,
          "tex": "a &= b \\label{one} \\\\ &= c \\notag \\\\ &= d \\tag{X} \\\\ &= e \\label{last} \\\\" },
        ["to ", { "type": "ref", "to": "last" }],
        { "type": "equation", "numbering": "(1)", "tex": "z" }
    ])));
    let got = runs(&layout);
    let at = |text: &str| find(&got, text).at;
    for (number, letter) in [("(1)", "𝑏"), ("(X)", "𝑑"), ("(2)", "𝑒"), ("(3)", "𝑧")] {
        assert!(
            (at(number).y - at(letter).y).abs() < 0.01,
            "{number}: {got:?}"
        );
        assert!(at(number).x > 250.0);
    }
    assert!((at("𝑏").x - at("𝑒").x).abs() < 3.0);
    let text: String = got.iter().map(|r| r.text.as_str()).collect();
    assert!(text.contains("Equation\u{a0}2"), "{text}");

    let wrong = |number_lines: bool, tex: &str| {
        problems(json!({ "type": "equation", "number-lines": number_lines, "tex": tex }))
    };
    assert!(wrong(false, "a \\\\ b \\label{x}").contains("number-lines"));
    assert!(wrong(true, "a \\label{x}\\label{y}").contains("second"));
    assert!(wrong(true, "\\begin{pmatrix} a \\label{x} \\end{pmatrix}").contains("matrix"));
    assert!(problems(json!({ "type": "math", "tex": "a \\tag{x}" })).contains("tag"));
}

#[test]
fn lines_go_on_on_the_next_page() {
    let tex: Vec<String> = (0..30)
        .map(|i| format!("x &= \\frac{{{i}}}{{2}}"))
        .collect();
    let tex = tex.join(" \\\\ ");
    for number_lines in [false, true] {
        let layout = layout_of(&document(json!([{
            "type": "equation", "breakable": true, "number-lines": number_lines,
            "numbering": "(1)", "tex": tex
        }])));
        assert!(layout.pages.len() > 2);
        assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
        let runs = runs(&layout);
        let numbers: Vec<&Run> = runs.iter().filter(|r| r.text.starts_with('(')).collect();
        assert_eq!(numbers.len(), if number_lines { 30 } else { 1 });
        let left: Vec<f64> = runs
            .iter()
            .filter(|r| r.text == "𝑥")
            .map(|r| r.at.x)
            .collect();
        assert!(left.iter().all(|x| (x - left[0]).abs() < 0.01), "{left:?}");
    }
    let whole = layout_of(&document(json!([
        { "type": "equation", "number-lines": true, "tex": tex }
    ])));
    assert!(whole.warnings.iter().any(|w| w.contains("breakable")));
}

#[test]
fn numbers_of_the_data_stay_together() {
    let doc = json!({ "medu": 1, "data": { "v": 12, "a": 3 },
        "content": [{ "type": "equation",
            "tex": r"x^{{v}} + \sqrt{{v}} + y_{{a}} + {{v}} = \frac{{v}}{{v}}" }] });
    let filled = medu::expand(&doc.to_string(), None, &Limits::default()).expect("fills");
    assert_eq!(
        filled["content"][0]["tex"],
        r"x^{12} + \sqrt{12} + y_{3} + 12 = \frac{12}{12}"
    );
}
