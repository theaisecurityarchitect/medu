//! SVG files as pictures.

use std::io::Cursor;

use medu::{Files, FontBook, Input, Limits, PageFormat, PageOptions};
use serde_json::{Value, json};

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn files(svg: &[u8]) -> Files {
    let mut files = Files::new();
    files.insert("a.svg", svg.to_vec());
    files
}

/// The pages and warnings of a document that holds a drawing.
fn pages(doc: &Value, svg: &[u8], format: PageFormat) -> Result<(Vec<u8>, Vec<String>), String> {
    let files = files(svg);
    let json = doc.to_string();
    let (fonts, limits) = (FontBook::new(), Limits::default());
    let input = Input {
        json: &json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let options = PageOptions {
        format,
        ..PageOptions::default()
    };
    let mut out = Vec::new();
    let done = medu::render_pages(&input, &options, &mut |_, _, file| {
        out = file;
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok((out, done.warnings))
}

/// A page of 100 by 100 points that the drawing fills.
fn page() -> Value {
    json!({ "medu": 1, "page": { "width": "100pt", "height": "100pt", "margin": "0pt" },
        "content": [{ "type": "image", "src": "a.svg", "width": "100pt", "alt": "x" }] })
}

/// The pixels of a drawing of 100 by 100 and what was warned about.
fn drawn(inside: &str) -> (Vec<[u8; 4]>, Vec<String>) {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 100 100">{inside}</svg>"#
    );
    let (file, warnings) = pages(&page(), svg.as_bytes(), PageFormat::Png { ppi: 72.0 })
        .unwrap_or_else(|e| panic!("{e}\n{inside}"));
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(png::Transformations::ALPHA);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf).unwrap();
    (buf.as_chunks::<4>().0.to_vec(), warnings)
}

fn check(inside: &str, places: &[(usize, usize, [u8; 4])]) {
    let (data, warnings) = drawn(inside);
    assert!(warnings.is_empty(), "{warnings:?}\n{inside}");
    for (x, y, color) in places {
        let found = data[y * 100 + x];
        let far = found.iter().zip(color).any(|(a, b)| a.abs_diff(*b) > 3);
        assert!(!far, "at {x}, {y} is {found:?}, not {color:?}\n{inside}");
    }
}

#[test]
fn shapes_and_their_paint() {
    check(
        r#"<rect x="10" y="10" width="30" height="30" fill="red"/><circle cx="70" cy="25" r="15" fill="blue"/>
           <path d="M10 60h30v30h-30zM20 70h10v10h-10z" fill="red" fill-rule="evenodd"/>
           <line x1="60" y1="75" x2="90" y2="75" stroke="blue" stroke-width="10"/>"#,
        &[
            (25, 25, RED),
            (5, 5, WHITE),
            (70, 25, BLUE),
            (12, 62, RED),
            (25, 75, WHITE),
            (75, 73, BLUE),
            (75, 82, WHITE),
        ],
    );
    // What is nearer wins: style over class over attribute.
    check(
        r#"<style>.b { fill: blue } #c rect { fill: red }</style>
           <rect class="b" width="20" height="20" fill="red"/>
           <rect class="b" x="30" width="20" height="20" style="fill:red"/>
           <g id="c"><rect x="60" width="20" height="20" fill="blue"/></g>
           <g color="red"><rect y="50" width="20" height="20" fill="currentColor"/></g>
           <rect x="30" y="50" width="20" height="20" fill="var(--x, blue)"/>"#,
        &[
            (10, 10, BLUE),
            (40, 10, RED),
            (70, 10, RED),
            (10, 60, RED),
            (40, 60, BLUE),
        ],
    );
    check(
        r#"<defs><linearGradient id="g"><stop offset=".5" stop-color="red"/><stop offset=".5" stop-color="blue"/></linearGradient>
           <pattern id="p" width="20" height="20" patternUnits="userSpaceOnUse"><rect width="10" height="20" fill="red"/></pattern></defs>
           <rect width="100" height="40" fill="url(#g)"/><rect y="50" width="100" height="40" fill="url(#p)"/>"#,
        &[
            (10, 10, RED),
            (90, 10, BLUE),
            (5, 70, RED),
            (15, 70, WHITE),
            (45, 70, RED),
        ],
    );
}

#[test]
fn dashes_begin_where_an_outline_begins() {
    // A quarter, from the right downwards.
    let ring = r#"<circle cx="50" cy="50" r="40" fill="none" stroke="red" stroke-width="10""#;
    let places = [
        (78, 78, RED),
        (22, 78, WHITE),
        (22, 22, WHITE),
        (78, 22, WHITE),
    ];
    check(
        &format!(r#"{ring} stroke-dasharray="62.8 1000"/>"#),
        &places,
    );
    check(
        &format!(r#"{ring} pathLength="100" stroke-dasharray="25 75"/>"#),
        &places,
    );
}

#[test]
fn parts_are_used_moved_and_cut_off() {
    check(
        r##"<defs><rect id="r" width="20" height="20" fill="red"/>
           <clipPath id="c"><rect width="10" height="100"/></clipPath>
           <mask id="m"><rect width="100" height="100" fill="white"/><rect x="50" width="50" height="100" fill="black"/></mask></defs>
           <use href="#r" x="70" y="70"/><use xlink:href="#r" transform="translate(40 70) scale(.5)"/>
           <g clip-path="url(#c)"><use href="#r"/></g>
           <rect y="40" width="100" height="20" fill="blue" mask="url(#m)"/>
           <g opacity=".5"><rect x="70" width="20" height="20" fill="red"/><rect x="70" width="20" height="20" fill="red"/></g>"##,
        &[
            (80, 80, RED),
            (45, 75, RED),
            (55, 75, WHITE),
            (5, 5, RED),
            (15, 5, WHITE),
            (25, 50, BLUE),
            (75, 50, WHITE),
            (80, 10, [255, 128, 128, 255]),
        ],
    );
    check(
        r#"<rect width="100" height="100" fill="red"/><rect width="50" height="100" fill="blue" style="mix-blend-mode:screen"/>"#,
        &[(20, 50, [255, 0, 255, 255]), (80, 50, RED)],
    );
}

#[test]
fn filters_change_the_pixels() {
    check(
        r#"<defs><filter id="o"><feOffset dx="30" dy="0" result="a"/><feFlood flood-color="blue"/><feComposite in2="a" operator="in"/></filter>
           <filter id="g" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="0 0 1 0 0 0 1 0 0 0 1 0 0 0 0 0 0 0 1 0"/></filter></defs>
           <rect x="10" y="10" width="20" height="20" fill="red" filter="url(#o)"/>
           <rect x="10" y="60" width="20" height="20" fill="red" filter="url(#g)"/>"#,
        &[(20, 20, WHITE), (34, 20, WHITE), (20, 70, BLUE)],
    );
    let (data, _) = drawn(
        r#"<defs><filter id="b"><feGaussianBlur stdDeviation="5"/></filter></defs><rect x="30" y="30" width="40" height="40" fill="red" filter="url(#b)"/>"#,
    );
    let pale = data[50 * 100 + 30];
    assert!((110..145).contains(&pale[1]), "{pale:?}");
}

#[test]
fn text_is_drawn_with_the_fonts_of_medu() {
    let (data, warnings) = drawn(
        r##"<text x="50" y="60" font-size="40" text-anchor="middle" fill="#00f">Hi<tspan dy="-10" fill="red">!</tspan></text>"##,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(data.contains(&BLUE) && data.iter().any(|c| c[0] > 200 && c[1] < 50));
}

#[test]
fn a_drawing_has_a_size_of_its_own() {
    let size = |head: &str, image: Value| {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" {head}><rect width="10" height="10"/></svg>"#
        );
        let mut image = image;
        image["type"] = json!("image");
        image["src"] = json!("a.svg");
        let doc = json!({ "medu": 1, "content": [image] }).to_string();
        let doc = medu::parse(&doc, &Limits::default()).unwrap();
        let files = files(svg.as_bytes());
        let layout =
            medu::layout_with_files(&doc, &FontBook::new(), &files, &Limits::default()).unwrap();
        fn find(frame: &medu::frame::Frame) -> Option<(f64, f64)> {
            frame.items.iter().find_map(|(_, item)| match item {
                medu::frame::Item::Image(i) => Some((i.size.w, i.size.h)),
                medu::frame::Item::Group(g) => find(&g.frame),
                _ => None,
            })
        }
        let (w, h) = find(&layout.pages[0].frame).expect("a picture");
        (w.round(), h.round())
    };
    // Pixels of CSS are three quarters of a point.
    assert_eq!(size(r#"width="40" height="20""#, json!({})), (30.0, 15.0));
    assert_eq!(
        size(r#"width="2in" height="72pt""#, json!({})),
        (144.0, 72.0)
    );
    assert_eq!(
        size(r#"viewBox="0 0 300 100""#, json!({ "width": "30pt" })),
        (30.0, 10.0)
    );
}

#[test]
fn every_output_takes_drawings() {
    for name in ["drawing", "filters"] {
        let path = format!("{}/tests/data/{name}.svg", env!("CARGO_MANIFEST_DIR"));
        let svg = std::fs::read(path).unwrap();
        let mut doc = page();
        let (file, warnings) = pages(&doc, &svg, PageFormat::Svg).expect(name);
        assert!(warnings.is_empty(), "{warnings:?}");
        let text = String::from_utf8(file).unwrap();
        roxmltree::Document::parse(&text).expect("well-formed");
        pages(&doc, &svg, PageFormat::Png { ppi: 100.0 }).expect(name);
        doc["info"] = json!({ "title": "T", "date": "2026-01-31" });
        let (fonts, limits) = (FontBook::new(), Limits::default());
        for pdf in [json!({}), json!({ "standard": "a-2b" })] {
            doc["pdf"] = pdf;
            let json = doc.to_string();
            let files = files(&svg);
            let input = Input {
                json: &json,
                data: None,
                fonts: &fonts,
                files: &files,
                limits: &limits,
            };
            assert!(medu::render(&input).expect(name).pdf.len() > 2000);
        }
    }
}

#[test]
fn what_cannot_be_drawn_is_said() {
    for (inside, word) in [
        (r##"<g id="a"><use href="#a"/></g>"##, "itself"),
        ("<foreignObject/>", "HTML"),
        (r#"<path d="M0 0h9v9 z q"/>"#, "damaged"),
        (
            r#"<image href="http://example.com/a.png" width="9" height="9"/>"#,
            "left out",
        ),
        (
            r#"<image href="/etc/hosts" width="9" height="9"/>"#,
            "left out",
        ),
        (
            r##"<filter id="t"><feTurbulence/></filter><rect width="9" height="9" filter="url(#t)"/>"##,
            "filters",
        ),
    ] {
        let (_, warnings) = drawn(inside);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(word) && w.contains("a.svg")),
            "{word}: {warnings:?}"
        );
    }
}

fn failure(svg: &str) -> String {
    let done = pages(&page(), svg.as_bytes(), PageFormat::Svg).map(|_| ());
    done.expect_err(&svg[..svg.len().min(200)])
}

#[test]
fn hostile_drawings_are_refused_or_stay_small() {
    let head = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9">"#;
    for (svg, word) in [
        ("<svg".to_owned(), "cannot be read"),
        ("<html/>".to_owned(), ""),
        (format!("{head}<g></svg>"), "cannot be read"),
    ] {
        let e = failure(&svg);
        assert!(e.contains(word), "{e}");
    }
    let started = std::time::Instant::now();
    // Entities that grow tenfold with every level.
    let mut laughs = String::from(r#"<!DOCTYPE svg [<!ENTITY a0 "lollollollol">"#);
    for i in 1..12 {
        let of = format!("&a{};", i - 1).repeat(10);
        laughs.push_str(&format!(r#"<!ENTITY a{i} "{of}">"#));
    }
    laughs.push_str(&format!("]>{head}<text>&a11;</text></svg>"));
    let _ = pages(&page(), laughs.as_bytes(), PageFormat::Svg);
    // Uses of uses, which double with every level.
    let mut uses = format!(r#"{head}<defs><rect id="u0" width="1" height="1"/>"#);
    for i in 1..40 {
        let of = format!(r##"<use href="#u{}"/>"##, i - 1).repeat(2);
        uses.push_str(&format!(r#"<g id="u{i}">{of}</g>"#));
    }
    uses.push_str(r##"</defs><use href="#u39"/></svg>"##);
    let _ = pages(&page(), uses.as_bytes(), PageFormat::Svg);
    // Filters, masks and patterns within each other.
    let mut masks = format!("{head}<defs>");
    for i in 0..60 {
        masks.push_str(&format!(
            r##"<mask id="m{i}"><rect width="9" height="9" fill="#fff" mask="url(#m{})"/></mask>"##,
            i + 1
        ));
    }
    masks.push_str(r##"</defs><rect width="9" height="9" mask="url(#m0)"/></svg>"##);
    let _ = pages(&page(), masks.as_bytes(), PageFormat::Png { ppi: 72.0 });
    let blur = format!(
        r##"{head}<filter id="f" x="-1e9" y="-1e9" width="1e12" height="1e12">{}</filter>{}</svg>"##,
        r#"<feGaussianBlur stdDeviation="1e9"/>"#.repeat(100),
        r##"<rect width="9" height="9" filter="url(#f)"/>"##.repeat(500)
    );
    let _ = pages(&page(), blur.as_bytes(), PageFormat::Png { ppi: 72.0 });
    let deep = format!(
        "{head}{}{}</svg>",
        "<g>".repeat(90_000),
        "</g>".repeat(90_000)
    );
    let _ = pages(&page(), deep.as_bytes(), PageFormat::Svg);
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

#[test]
fn changed_drawings_never_break_the_reader() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut below = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    let odd = [
        "0",
        "-1",
        "1e30",
        "-1e30",
        "NaN",
        "1e-30",
        "%",
        "url(#a)",
        "none",
        "",
        "e",
        ",",
        "#",
        "\"",
        "99999999999",
        "calc(",
        "ü",
    ];
    for name in ["drawing", "filters"] {
        let path = format!("{}/tests/data/{name}.svg", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(path).unwrap();
        for round in 0..24 {
            let mut text = text.clone();
            for _ in 0..=below(6) {
                let mut at = below(text.len());
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                // Mostly numbers, as those lead furthest into the reader.
                let digits = text[at..].find(|c: char| c.is_ascii_digit());
                let from = digits.filter(|_| round % 4 != 0).map_or(at, |d| at + d);
                let len = text[from..].chars().next().map_or(0, char::len_utf8);
                text.replace_range(from..from + len, odd[below(odd.len())]);
            }
            let format = if round % 2 == 0 {
                PageFormat::Svg
            } else {
                PageFormat::Png { ppi: 36.0 }
            };
            let _ = pages(&page(), text.as_bytes(), format);
        }
    }
}

const GREEN: [u8; 4] = [0, 128, 0, 255];

#[test]
fn what_is_not_understood_does_not_hide_what_is() {
    // As draw.io and Figma write it.
    check(
        r##"<rect width="50" height="50" fill="#f00" style="fill: light-dark(#ff0000, #121212)"/>
        <rect x="50" width="50" height="50" style="fill:blue;fill:color(rec9999 0 0 1)"/>
        <rect y="50" width="50" height="50" fill="red" style="fill:strange(1)"/>
        <rect x="50" y="50" width="50" height="50" style="fill:color(srgb 0 0 1 / 100%)"/>"##,
        &[(25, 25, RED), (75, 25, BLUE), (25, 75, RED), (75, 75, BLUE)],
    );
    check(
        r#"<rect width="100" height="100" style="fill:color(display-p3 0.9176 0.2003 0.1386)"/>"#,
        &[(50, 50, RED)],
    );
}

#[test]
fn important_and_short_declarations() {
    check(
        r#"<style>.i{fill:green !important} .m{marker:none} @media screen{.s{fill:blue}}</style>
        <rect width="50" height="50" class="i" style="fill:red"/>
        <rect x="50" width="50" height="50" class="s"/>"#,
        &[(25, 25, GREEN), (75, 25, BLUE)],
    );
    // The short form weighs more than the attribute, but less than what
    // follows it.
    let wide = |text: &str| {
        let (data, _) = drawn(text);
        (0..100)
            .filter(|x| (0..100).any(|y| data[y * 100 + x] != WHITE))
            .count()
    };
    let plain = wide(r#"<text y="50" font-size="10">mmm</text>"#);
    let short = wide(
        r#"<style>.t{font:10px serif}</style><text y="50" class="t" font-size="30">mmm</text>"#,
    );
    let long = wide(r#"<text y="50" style="font:10px serif;font-size:20px">mmm</text>"#);
    assert_eq!(plain, short);
    assert!(long > short + 10, "{long} {short}");
}

#[test]
fn the_content_of_a_pattern_begins_at_its_corner() {
    check(
        r##"<defs><pattern id="p" width="1" height="1"><rect width="60" height="60" fill="red"/></pattern>
        <pattern id="q" x="60" y="60" width="20" height="20" patternUnits="userSpaceOnUse">
          <rect width="20" height="20" fill="blue"/></pattern></defs>
        <rect x="35" y="5" width="60" height="50" fill="url(#p)"/>
        <rect x="60" y="60" width="40" height="40" fill="url(#q)"/>"##,
        &[(37, 7, RED), (92, 50, RED), (70, 70, BLUE), (95, 95, BLUE)],
    );
}

#[test]
fn lines_without_a_length_are_dots() {
    check(
        r#"<g stroke="red" stroke-width="20" stroke-linecap="round"><path d="M20 20h0"/>
        <path d="M50 20L50 20M10 90L40 90"/></g>
        <line x1="80" y1="20" x2="80" y2="20" stroke="blue" stroke-width="20" stroke-linecap="square"/>
        <path d="M20 60h0" stroke="red" stroke-width="20"/><path d="M50 60" stroke="red"
          stroke-width="20" stroke-linecap="round"/>"#,
        &[
            (20, 20, RED),
            (50, 20, RED),
            (12, 12, WHITE),
            (72, 12, BLUE),
            (25, 90, RED),
            (20, 60, WHITE),
            (50, 60, WHITE),
        ],
    );
}

#[test]
fn lines_that_keep_their_width_and_elements_turned_about_themselves() {
    check(
        r#"<g transform="scale(10 2)"><path d="M1 10H9" stroke="red" stroke-width="10"
          vector-effect="non-scaling-stroke"/></g>
        <rect x="60" y="60" width="30" height="10" fill="blue"
          style="transform-box:fill-box;transform-origin:center;transform:rotate(90deg)"/>"#,
        &[
            (50, 20, RED),
            (50, 13, WHITE),
            (50, 27, WHITE),
            (75, 52, BLUE),
            (75, 78, BLUE),
            (62, 65, WHITE),
        ],
    );
}

#[test]
fn markers_take_the_colors_of_their_line() {
    check(
        r##"<marker id="m" markerWidth="4" markerHeight="4" refX="2" refY="2"><rect width="4"
          height="4" fill="context-stroke"/></marker>
        <path d="M10 50H50" stroke="red" stroke-width="5" marker-end="url(#m)"/>
        <path d="M60 50H90" stroke="blue" stroke-width="5" style="marker-end:url(#m)"/>"##,
        &[(50, 42, RED), (90, 42, BLUE)],
    );
}

#[test]
fn several_outlines_with_holes_cut_off_together() {
    check(
        r##"<clipPath id="o"><rect x="60" y="60" width="20" height="40"/></clipPath>
        <clipPath id="c"><path clip-rule="evenodd" d="M0 0H50V50H0zM15 15H35V35H15z"/>
          <rect x="60" y="60" width="40" height="40" clip-path="url(#o)"/></clipPath>
        <rect width="100" height="100" fill="red" clip-path="url(#c)"/>"##,
        &[
            (5, 5, RED),
            (25, 25, WHITE),
            (70, 70, RED),
            (90, 70, WHITE),
            (70, 20, WHITE),
        ],
    );
}

#[test]
fn round_corners_copies_and_letters_without_a_size() {
    check(
        r##"<defs><svg id="s" x="10" y="10" width="20" height="20"><rect width="20" height="20" fill="red"/></svg>
        <symbol id="y" transform="scale(2)"><rect width="10" height="10" fill="blue"/></symbol></defs>
        <use href="#s" x="10"/><use href="#y" x="60" y="0" width="10" height="10"/>
        <rect y="40" width="12" height="60" rx="50" fill="red"/>
        <text x="50" y="80" font-size="0">hidden</text>"##,
        &[
            (30, 20, RED),
            (15, 20, WHITE),
            (78, 18, BLUE),
            (85, 5, WHITE),
            (6, 70, RED),
            // An ellipse, not a pill.
            (1, 45, WHITE),
            (55, 78, WHITE),
        ],
    );
}

#[test]
fn text_fills_the_length_it_is_given() {
    for adjust in ["spacing", "spacingAndGlyphs"] {
        let (data, warnings) = drawn(&format!(
            r#"<text x="90" y="50" font-size="10" text-anchor="end" textLength="80" lengthAdjust="{adjust}">HiiiiH</text>"#
        ));
        assert!(warnings.is_empty(), "{warnings:?}");
        let used: Vec<usize> = (0..100)
            .filter(|x| (0..100).any(|y| data[y * 100 + x] != WHITE))
            .collect();
        let (first, last) = (used[0], used[used.len() - 1]);
        assert!(
            (9..=12).contains(&first) && (87..=91).contains(&last),
            "{first} {last}"
        );
    }
}

#[test]
fn what_is_left_out_is_said() {
    for (svg, word) in [
        (r#"<text y="9" rotate="20">a</text>"#, "turned one by one"),
        (
            r#"<text y="9" writing-mode="vertical-rl">a</text>"#,
            "top to bottom",
        ),
        (
            "<style>@media (min-width: 5cm){rect{fill:red}}</style><rect width='9' height='9'/>",
            "style sheet",
        ),
        (
            "<style>rect:is(.a){fill:red}</style><rect width='9' height='9'/>",
            "style sheet",
        ),
        (
            "<style>@font-face{font-family:x;src:url(x)}</style><rect width='9' height='9'/>",
            "fonts of its own",
        ),
    ] {
        let (_, warnings) = drawn(svg);
        assert!(warnings.iter().any(|w| w.contains(word)), "{warnings:?}");
    }
}

#[test]
fn files_of_all_kinds_are_read() {
    let check = |data: &[u8]| {
        let (file, warnings) = pages(&page(), data, PageFormat::Svg).expect("readable");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(String::from_utf8_lossy(&file).contains("#ff0000"));
    };
    let inside = r#"width="9" height="9"><rect width="9" height="9" fill="red"/>"#;
    let plain = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {inside}</svg>"#);
    check(
        format!(
            "<!DOCTYPE svg [<!-- don't --> <!ENTITY a \"b\">]>{}<!-- -->",
            plain
        )
        .as_bytes(),
    );
    check(
        br#"<?xml version="1.0"?><s:svg xmlns:s="http://www.w3.org/2000/svg" width="9" height="9"><s:rect width="9" height="9" fill="red"/></s:svg>"#,
    );
    let mut wide = vec![0xff, 0xfe];
    wide.extend(plain.encode_utf16().flat_map(u16::to_le_bytes));
    check(&wide);
    let mut west = br#"<?xml version="1.0" encoding="ISO-8859-1"?><!-- "#.to_vec();
    west.push(0xfc);
    west.extend(b" -->");
    west.extend(plain.as_bytes());
    check(&west);
    let pack = |data: &[u8]| {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut out, data).unwrap();
        out.finish().unwrap()
    };
    check(&pack(plain.as_bytes()));
    // A small file that becomes a huge one.
    let bomb = pack(&vec![b' '; 40 << 20]);
    let e = pages(&page(), &bomb, PageFormat::Svg).map_or_else(|e| e, |p| p.1.join(" "));
    assert!(e.contains("larger than 32 MB"), "{e}");
}

// Too slow without optimization; run with --release.
#[test]
#[cfg_attr(debug_assertions, ignore)]
fn many_shadows_are_drawn_coarser_and_never_fail() {
    use std::fmt::Write;
    let mut svg = String::from(
        r#"<filter id="f"><feGaussianBlur in="SourceAlpha" stdDeviation="1"/><feOffset dx="1" dy="1"/>
        <feFlood/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#,
    );
    for i in 0..40 {
        let _ = write!(
            svg,
            r##"<rect x="{i}" y="{i}" width="60" height="60" fill="red" filter="url(#f)"/>"##
        );
    }
    let (data, warnings) = drawn(&svg);
    assert_eq!(data[50 * 100 + 50], RED);
    assert!(
        warnings.iter().any(|w| w.contains("filters")),
        "{warnings:?}"
    );
}

#[test]
fn heavy_style_sheets_and_markers_end_in_time() {
    use std::fmt::Write;
    let start = std::time::Instant::now();
    let mut rules = String::new();
    for i in 0..5000 {
        let _ = write!(rules, ".x{i}.y{i}{{fill:red}}");
    }
    let many = "a ".repeat(1_000_000);
    let svg = format!(
        r##"<style>{rules}</style><g id="g"><rect class="{many}" width="9" height="9"/></g>{}"##,
        r##"<use href="#g"/>"##.repeat(60)
    );
    drawn(&svg);
    let lines = "fill:red;".repeat(400_000);
    drawn(&format!(
        "<style>rect{{{lines}}}</style>{}",
        "<rect width='9' height='9'/>".repeat(300)
    ));
    // Each marker would copy the whole outline it is cut off at.
    let outline = "1 1 ".repeat(50_000);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><clipPath id="c"><polygon points="{outline}"/></clipPath>
        <marker id="m"><g clip-path="url(#c)"><rect width="3" height="3"/></g></marker>
        <polyline points="{outline}" marker-mid="url(#m)" stroke="red"/></svg>"##
    );
    let e = pages(&page(), svg.as_bytes(), PageFormat::Svg).expect_err("too much");
    assert!(e.contains("too many pieces"), "{e}");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// A PDF of a document.
fn pdf(doc: &Value, svg: &[u8]) -> Vec<u8> {
    let json = doc.to_string();
    let files = files(svg);
    let (fonts, limits) = (FontBook::new(), Limits::default());
    let input = Input {
        json: &json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    medu::render(&input).expect("a PDF").pdf
}

#[test]
fn a_drawing_is_written_once() {
    use std::fmt::Write;
    let mut svg =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="90">"#);
    for i in 0..400 {
        let _ = write!(
            svg,
            r#"<path d="M{i} 3L{} 77.{i}Q3 {i} 4 {i}z" fill="red"/>"#,
            i * 7 % 90
        );
    }
    svg.push_str("</svg>");
    let of = |pages: usize| {
        let content: Vec<Value> = (0..pages)
            .flat_map(|_| [json!("a"), json!({ "type": "pagebreak" })])
            .collect();
        let doc = json!({ "medu": 1, "page": { "header": { "type": "image", "src": "a.svg", "width": "10mm", "alt": "x" } },
            "content": content });
        pdf(&doc, svg.as_bytes()).len()
    };
    let (one, many) = (of(2), of(50));
    assert!(many < one + 48 * 2500, "{one} {many}");
}
