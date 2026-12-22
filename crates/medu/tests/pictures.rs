//! Pages as SVG and PNG.

use std::io::Cursor;

use medu::{Files, FontBook, Input, Limits, PageFormat, PageOptions};
use serde_json::{Value, json};

struct Shot {
    width: usize,
    height: usize,
    /// Red, green, blue and opacity.
    data: Vec<[u8; 4]>,
}

impl Shot {
    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        self.data[y * self.width + x]
    }

    fn near(&self, x: usize, y: usize, c: [u8; 4]) {
        let found = self.at(x, y);
        let far = found.iter().zip(c).any(|(a, b)| a.abs_diff(b) > 3);
        assert!(!far, "at {x}, {y} is {found:?}, not {c:?}");
    }
}

fn pages(
    doc: &Value,
    options: &PageOptions,
    fonts: &FontBook,
    limits: &Limits,
) -> Result<Vec<Vec<u8>>, String> {
    let mut files = Files::new();
    let logo = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/logo.png"));
    files.insert("logo.png", logo.unwrap());
    let json = doc.to_string();
    let input = Input {
        json: &json,
        data: None,
        fonts,
        files: &files,
        limits,
    };
    let mut out = Vec::new();
    let done = medu::render_pages(&input, options, &mut |_, _, file| {
        out.push(file);
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
    Ok(out)
}

fn shot(file: &[u8]) -> Shot {
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(png::Transformations::ALPHA);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    Shot {
        width: info.width as usize,
        height: info.height as usize,
        data: buf
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect(),
    }
}

fn options(ppi: f64) -> PageOptions {
    PageOptions {
        format: PageFormat::Png { ppi },
        ..PageOptions::default()
    }
}

/// A page of 100 by 100 points without margins, one pixel for each point.
fn small(content: Value) -> Shot {
    let doc = json!({ "medu": 1, "page": { "width": "100pt", "height": "100pt", "margin": "0pt" },
        "content": content });
    let files = pages(&doc, &options(72.0), &FontBook::new(), &Limits::default()).unwrap();
    shot(&files[0])
}

fn svg(doc: &Value, fonts: &FontBook) -> String {
    let options = PageOptions {
        format: PageFormat::Svg,
        ..PageOptions::default()
    };
    let files = pages(doc, &options, fonts, &Limits::default()).unwrap();
    let text = String::from_utf8(files[0].clone()).unwrap();
    roxmltree::Document::parse(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    text
}

const WHITE: [u8; 4] = [255; 4];

fn rect(fill: Value) -> Value {
    json!({ "type": "rect", "width": "50pt", "height": "50pt", "stroke": "none", "fill": fill })
}

#[test]
fn shapes_are_filled() {
    let s = small(json!([rect(json!("#ff0000"))]));
    assert_eq!((s.width, s.height), (100, 100));
    s.near(0, 0, [255, 0, 0, 255]);
    s.near(49, 49, [255, 0, 0, 255]);
    s.near(50, 49, WHITE);
    s.near(49, 50, WHITE);
    // Half a pixel is half covered.
    let s = small(
        json!([{ "type": "rect", "width": "10.5pt", "height": "10pt",
        "stroke": "none", "fill": "black" }]),
    );
    s.near(10, 5, [128, 128, 128, 255]);
    // See-through colours mix with the ground.
    let s = small(json!([rect(json!("#0000ff80"))]));
    s.near(10, 10, [127, 127, 255, 255]);
}

#[test]
fn rules_of_filling() {
    // A star that crosses itself.
    let star = |rule: &str| {
        small(
            json!([{ "type": "polygon", "stroke": "none", "fill": "black", "fill_rule": rule,
            "points": [[50, 0], [80, 95], [2, 36], [98, 36], [20, 95]] }]),
        )
        .at(50, 50)
    };
    assert_eq!(star("non-zero"), [0, 0, 0, 255]);
    assert_eq!(star("even-odd"), WHITE);
}

#[test]
fn strokes_have_corners_and_dashes() {
    let line = |more: Value| {
        let mut l = json!({ "type": "polygon", "points": [[20, 20], [80, 20], [80, 80], [20, 80]],
            "stroke": { "thickness": "10pt", "paint": "black" } });
        for (k, v) in more.as_object().unwrap() {
            l["stroke"][k] = v.clone();
        }
        small(json!([l]))
    };
    let s = line(json!({}));
    for (x, y) in [(15, 15), (50, 15), (50, 24), (84, 84)] {
        s.near(x, y, [0, 0, 0, 255]);
    }
    for (x, y) in [(14, 50), (25, 50), (50, 50), (85, 50)] {
        s.near(x, y, WHITE);
    }
    line(json!({ "join": "bevel" })).near(15, 15, WHITE);
    line(json!({ "join": "round" })).near(15, 15, WHITE);
    let s = line(json!({ "dash": ["10pt", "10pt"] }));
    s.near(25, 20, [0, 0, 0, 255]);
    s.near(35, 20, WHITE);
    s.near(45, 20, [0, 0, 0, 255]);
}

#[test]
fn gradients_and_patterns() {
    let s = small(json!([rect(
        json!({ "gradient": "linear", "stops": ["#000", "#fff"], "space": "rgb" })
    )]));
    s.near(0, 10, [3, 3, 3, 255]);
    s.near(25, 10, [130, 130, 130, 255]);
    s.near(49, 10, [252, 252, 252, 255]);
    let s = small(json!([rect(
        json!({ "gradient": "conic", "steps": 4, "space": "rgb",
        "stops": ["#f00", "#00f"] })
    )]));
    s.near(40, 40, [255, 0, 0, 255]);
    s.near(40, 10, [0, 0, 255, 255]);
    let s = small(json!([rect(
        json!({ "gradient": "radial", "stops": ["#f00", "#00f"] })
    )]));
    assert!(s.at(25, 25)[0] > 240 && s.at(0, 0)[2] > 250);
    let s = small(json!([rect(
        json!({ "pattern": "stripes", "color": "#f00", "background": "#00f",
        "gap": "10pt", "thickness": "4pt" })
    )]));
    s.near(20, 5, [255, 0, 0, 255]);
    s.near(20, 0, [0, 0, 255, 255]);
}

#[test]
fn the_ground_covers_the_page() {
    let doc = json!({ "medu": 1, "page": { "width": "20.3pt", "height": "20.3pt", "margin": "0pt",
        "fill": { "gradient": "linear", "stops": ["#f00", "#f00"] } }, "content": [] });
    let files = pages(&doc, &options(72.0), &FontBook::new(), &Limits::default()).unwrap();
    let s = shot(&files[0]);
    assert_eq!((s.width, s.height), (21, 21));
    s.near(0, 0, [255, 0, 0, 255]);
    s.near(20, 20, [255, 0, 0, 255]);
}

#[test]
fn pages_may_be_see_through() {
    let doc = json!({ "medu": 1, "page": { "width": "60pt", "height": "60pt", "margin": "0pt" },
        "content": [rect(json!("#ff000080"))] });
    let options = PageOptions {
        transparent: true,
        ..options(72.0)
    };
    let files = pages(&doc, &options, &FontBook::new(), &Limits::default()).unwrap();
    let s = shot(&files[0]);
    s.near(10, 10, [255, 0, 0, 128]);
    s.near(55, 55, [0, 0, 0, 0]);
}

#[test]
fn content_is_cut_off() {
    let s = small(
        json!([{ "type": "block", "width": "30pt", "height": "30pt", "radius": "15pt",
        "clip": true, "content": [rect(json!("black"))] }]),
    );
    s.near(15, 15, [0, 0, 0, 255]);
    s.near(1, 1, WHITE);
    s.near(35, 15, WHITE);
}

#[test]
fn pictures_are_drawn() {
    let image = |width: &str| json!([{ "type": "image", "src": "logo.png", "width": width }]);
    let colors = |s: &Shot| s.data.iter().filter(|c| **c != WHITE).count();
    let large = colors(&small(image("80pt")));
    let little = colors(&small(image("8pt")));
    assert!(
        large > 3000 && (30..70).contains(&little),
        "{large} {little}"
    );
    let damaged = json!({ "medu": 1, "content": [{ "type": "image", "width": "1cm",
        "src": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQ=" }] });
    let e = pages(
        &damaged,
        &options(72.0),
        &FontBook::new(),
        &Limits::default(),
    )
    .unwrap_err();
    assert!(e.contains("picture"), "{e}");
}

#[test]
fn the_wanted_pages_are_drawn() {
    let doc = json!({ "medu": 1, "page": { "width": "50pt", "height": "50pt" },
        "content": ["a", { "type": "pagebreak" }, "b", { "type": "pagebreak" }, "c"] });
    let fonts = FontBook::new();
    let count = |ranges: Vec<(usize, usize)>| {
        let o = PageOptions {
            pages: ranges,
            ..options(72.0)
        };
        pages(&doc, &o, &fonts, &Limits::default()).map(|f| f.len())
    };
    assert_eq!(count(vec![]), Ok(3));
    assert_eq!(count(vec![(3, 3), (1, 1)]), Ok(2));
    assert_eq!(count(vec![(2, usize::MAX), (2, 2)]), Ok(2));
    assert!(count(vec![(4, 4)]).is_err());
    assert!(count(vec![(0, 1)]).is_err());
}

#[test]
fn large_pages_are_refused() {
    let doc = json!({ "medu": 1, "content": ["a"] });
    let fonts = FontBook::new();
    for ppi in [2400.0, 0.0, f64::NAN, 1.0e9] {
        assert!(
            pages(&doc, &options(ppi), &fonts, &Limits::default()).is_err(),
            "{ppi}"
        );
    }
    let limits = Limits {
        max_page_pixels: 10_000,
        ..Limits::default()
    };
    let e = pages(&doc, &options(72.0), &fonts, &limits).unwrap_err();
    assert!(e.contains("pixels"), "{e}");
}

#[test]
fn svg_is_sound() {
    let doc = json!({ "medu": 1, "info": { "title": "A <b> & \"c\"" },
        "content": [
            { "type": "heading", "text": "Text", "label": "top", "color": { "gradient": "conic", "stops": ["red", "blue"] } },
            ["See ", { "type": "link", "to": "https://example.org/?a=1&b=\"2\"", "text": "this" }, " and ", { "type": "ref", "to": "top" }],
            { "type": "image", "src": "logo.png", "width": "1cm", "alt": "A <logo>" },
            rect(json!({ "pattern": "dots", "color": "teal" })),
            rect(json!({ "gradient": "linear", "stops": ["#f000", "blue"] })),
        ] });
    let text = svg(&doc, &FontBook::new());
    let xml = roxmltree::Document::parse(&text).unwrap();
    let find = |tag: &str| {
        xml.descendants()
            .filter(|n| n.has_tag_name(("http://www.w3.org/2000/svg", tag)))
            .collect::<Vec<_>>()
    };
    assert_eq!(find("title")[0].text(), Some("A <b> & \"c\""));
    let links: Vec<_> = find("a")
        .iter()
        .filter_map(|a| a.attribute("href"))
        .collect();
    assert_eq!(links[0], "https://example.org/?a=1&b=\"2\"");
    // All names that are used are defined.
    let names: Vec<_> = xml
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    for part in text.split("url(#").skip(1) {
        let name = part.split(')').next().unwrap();
        assert!(names.contains(&name), "{name}");
    }
    for link in xml
        .descendants()
        .filter_map(|n| n.attribute("href")?.strip_prefix('#'))
    {
        assert!(names.contains(&link), "{link}");
    }
    assert!(links.iter().any(|l| l.starts_with('#')));
    for tag in ["linearGradient", "pattern", "image", "clipPath"] {
        assert!(!find(tag).is_empty(), "{tag}");
    }
}

/// The bundled font with tables that paint the letter A in colours.
fn colored(colr: &[u8], cpal: &[u8]) -> FontBook {
    let book = FontBook::new();
    let font = book
        .select("Libertinus Serif", medu::font::Face::REGULAR)
        .unwrap();
    let data: &[u8] = (**font.data()).as_ref();
    let be = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..count)
        .map(|i| {
            let at = 12 + 16 * i;
            let (from, len) = (be(at + 8), be(at + 12));
            (
                data[at..at + 4].try_into().unwrap(),
                data[from..from + len].to_vec(),
            )
        })
        .collect();
    tables.push((*b"COLR", colr.to_vec()));
    tables.push((*b"CPAL", cpal.to_vec()));
    tables.sort();
    let mut head = data[..4].to_vec();
    head.extend((tables.len() as u16).to_be_bytes());
    head.extend([0; 6]);
    let mut body = Vec::new();
    for (tag, table) in &tables {
        head.extend(tag);
        head.extend([0; 4]);
        head.extend(((12 + 16 * tables.len() + body.len()) as u32).to_be_bytes());
        head.extend((table.len() as u32).to_be_bytes());
        body.extend(table);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    head.extend(body);
    let mut book = FontBook::empty();
    assert_eq!(book.add(head), 1);
    book
}

fn ids() -> [u16; 3] {
    let book = FontBook::new();
    let font = book
        .select("Libertinus Serif", medu::font::Face::REGULAR)
        .unwrap();
    ['A', 'O', 'H'].map(|c| font.glyph(c).unwrap().0)
}

/// Two colours: red, and blue that is half see-through.
fn palette() -> Vec<u8> {
    let mut out: Vec<u8> = [0_u16, 2, 1, 2]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect();
    out.extend(14_u32.to_be_bytes());
    out.extend([0, 0]);
    out.extend([0, 0, 255, 255, 255, 0, 0, 128]);
    out
}

fn letter(book: &FontBook) -> (Shot, String) {
    let doc = json!({ "medu": 1, "page": { "width": "100pt", "height": "100pt", "margin": "0pt" },
        "content": [{ "type": "paragraph", "size": "100pt", "text": "A" }] });
    let files = pages(&doc, &options(72.0), book, &Limits::default()).unwrap();
    let t = svg(&doc, book);
    (shot(&files[0]), t)
}

#[test]
fn coloured_letters_in_layers() {
    let [a, o, h] = ids();
    let mut colr: Vec<u8> = [0_u16, 1].iter().flat_map(|v| v.to_be_bytes()).collect();
    colr.extend(14_u32.to_be_bytes());
    colr.extend(20_u32.to_be_bytes());
    colr.extend(
        [2_u16, a, 0, 2, o, 0, h, 0xffff]
            .iter()
            .flat_map(|v| v.to_be_bytes()),
    );
    let (s, text) = letter(&colored(&colr, &palette()));
    let reds = s.data.iter().filter(|c| **c == [255, 0, 0, 255]).count();
    let blacks = s.data.iter().filter(|c| **c == [0, 0, 0, 255]).count();
    assert!(reds > 200 && blacks > 200, "{reds} {blacks}");
    assert!(text.contains("#ff0000") && !text.contains("<image"));
}

#[test]
fn coloured_letters_that_are_mixed() {
    let [a, o, h] = ids();
    // A red H seen only where there is an O.
    let mut colr: Vec<u8> = [1_u16, 0].iter().flat_map(|v| v.to_be_bytes()).collect();
    colr.extend([0_u32, 0].iter().flat_map(|v| v.to_be_bytes()));
    colr.extend([0, 0]);
    colr.extend([34_u32, 0, 0, 0, 0].iter().flat_map(|v| v.to_be_bytes()));
    assert_eq!(colr.len(), 34);
    colr.extend(1_u32.to_be_bytes());
    colr.extend(a.to_be_bytes());
    colr.extend(10_u32.to_be_bytes());
    let glyph = |id: u16| {
        let mut p = vec![10, 0, 0, 6];
        p.extend(id.to_be_bytes());
        p.extend([2, 0, 0, 0x40, 0]);
        p
    };
    // The two parts stand behind the eight bytes that mix them.
    colr.extend([32, 0, 0, 8, 5, 0, 0, 19]);
    colr.extend(glyph(h));
    colr.extend(glyph(o));
    let (s, text) = letter(&colored(&colr, &palette()));
    let reds = s.data.iter().filter(|c| **c == [255, 0, 0, 255]).count();
    assert!((50..600).contains(&reds), "{reds}");
    assert!(text.contains("<image"));
}

/// A picture of 4 by 2 pixels whose only frame is one red pixel.
fn little_frame() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = gif::Encoder::new(&mut out, 4, 2, &[255, 0, 0]).unwrap();
    encoder
        .write_frame(&gif::Frame {
            width: 1,
            height: 1,
            left: 2,
            top: 1,
            buffer: vec![0].into(),
            ..gif::Frame::default()
        })
        .unwrap();
    drop(encoder);
    out
}

#[test]
fn little_frames_stand_where_they_belong() {
    let doc = json!({ "medu": 1, "page": { "width": "40pt", "height": "20pt", "margin": "0pt" },
        "content": [{ "type": "image", "src": "a.gif", "width": "40pt", "scaling": "pixelated" }] });
    let mut files = Files::new();
    files.insert("a.gif", little_frame());
    let (json, fonts, limits) = (doc.to_string(), FontBook::new(), Limits::default());
    let input = Input {
        json: &json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let mut out = Vec::new();
    medu::render_pages(&input, &options(72.0), &mut |_, _, f| {
        out = f;
        Ok(())
    })
    .unwrap();
    let s = shot(&out);
    s.near(25, 15, [255, 0, 0, 255]);
    for (x, y) in [(15, 15), (35, 15), (25, 5)] {
        s.near(x, y, WHITE);
    }
    std::fs::write("/tmp/little.gif", little_frame()).unwrap();
}

/// What the format guide shows works in the other formats as well.
#[test]
fn examples_of_the_guide() {
    let guide =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/FORMAT.md"));
    let (guide, fonts) = (guide.unwrap(), FontBook::new());
    for block in guide.split("```json\n").skip(1) {
        let mut doc: Value = serde_json::from_str(block.split("```").next().unwrap()).unwrap();
        // Pictures cannot have it, which is said.
        if let Some(setup) = doc.get_mut("pdf").and_then(Value::as_object_mut) {
            setup.remove("encryption");
        }
        svg(&doc, &fonts);
        for file in pages(&doc, &options(30.0), &fonts, &Limits::default()).unwrap() {
            assert!(shot(&file).width > 10);
        }
    }
}

fn line(path: &str, stroke: Value) -> Value {
    json!([{ "type": "curve", "path": path, "stroke": stroke }])
}

#[test]
fn dots_begin_at_the_start() {
    let s = small(line(
        "M10 20 L90 20",
        json!({ "thickness": "6pt", "cap": "round", "dash": [0, 20] }),
    ));
    let dark: Vec<bool> = (0..100).map(|x| s.at(x, 20)[0] < 128).collect();
    assert_eq!(
        dark.windows(2).filter(|w| !w[0] && w[1]).count(),
        4,
        "{dark:?}"
    );
    assert!(dark[10] && dark[30] && dark[50] && dark[70]);
    // Square dots lie along the line.
    let s = small(line(
        "M30 30 L80 80",
        json!({ "thickness": "20pt", "cap": "square", "dash": [0, 200] }),
    ));
    s.near(30, 18, [0, 0, 0, 255]);
    s.near(21, 21, WHITE);
}

#[test]
fn lines_that_turn_back_are_round_there() {
    for path in ["M20 30 L60 30 L20 30", "M20 30 L60 30 Z"] {
        let s = small(line(path, json!({ "thickness": "20pt", "join": "round" })));
        s.near(67, 30, [0, 0, 0, 255]);
        s.near(69, 22, WHITE);
    }
}

#[test]
fn thin_lines_are_seen() {
    let s = small(line("M0 20.5 L90 20.5", json!("0.01pt")));
    assert!(s.at(40, 20)[0] < 140);
    let s = small(line("M0 20.5 L90 20.5", json!("0pt")));
    s.near(40, 20, WHITE);
    let s = small(line(
        "M20 20 L20 20",
        json!({ "thickness": "9pt", "cap": "round" }),
    ));
    s.near(20, 20, WHITE);
}

#[test]
fn endless_dashes_are_refused() {
    let doc = json!({ "medu": 1, "page": { "width": 5000, "height": 5000, "margin": 10 },
        "content": [{ "type": "line", "length": 14000, "stroke": { "thickness": 4000,
            "paint": { "gradient": "conic", "stops": ["red", "blue"] }, "cap": "round", "dash": [0.01, 0.13] } }] });
    for format in [PageFormat::Svg, PageFormat::Png { ppi: 20.0 }] {
        let options = PageOptions {
            format,
            ..PageOptions::default()
        };
        let e = pages(&doc, &options, &FontBook::new(), &Limits::default()).unwrap_err();
        assert!(e.contains("dashes"), "{e}");
    }
}

#[test]
fn clips_may_be_nested_to_the_limit() {
    let mut inner = json!("x");
    for _ in 0..40 {
        inner = json!({ "type": "block", "clip": true, "radius": 5, "width": "100%", "height": "100%", "content": [inner] });
    }
    let doc = json!({ "medu": 1, "content": [inner] });
    let files = pages(&doc, &options(144.0), &FontBook::new(), &Limits::default()).unwrap();
    assert_eq!(files.len(), 1);
}

#[test]
fn time_is_up_for_every_page() {
    let limits = Limits {
        max_time: Some(std::time::Duration::from_millis(1500)),
        ..Limits::default()
    };
    let content: Vec<Value> = (0..300).map(|_| json!({ "type": "pagebreak" })).collect();
    let doc = json!({ "medu": 1, "page": { "width": 5000, "height": 5000 }, "content": content });
    let e = pages(&doc, &options(72.0), &FontBook::new(), &limits).unwrap_err();
    assert!(e.contains("too long"), "{e}");
}

#[test]
fn conic_text_stays_small() {
    let doc = json!({ "medu": 1, "content": [{ "type": "paragraph", "text": "many words ".repeat(300),
        "color": { "gradient": "conic", "stops": ["red", "blue"] } }] });
    let text = svg(&doc, &FontBook::new());
    assert!(text.len() < 6_000_000, "{}", text.len());
}

#[test]
fn addresses_have_no_spaces() {
    let doc =
        json!({ "medu": 1, "content": [[{ "type": "link", "to": "https://a b", "text": "x" }]] });
    let doc = medu::parse(&doc.to_string(), &Limits::default()).unwrap();
    let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).unwrap();
    assert!(out.warnings[0].contains("%20"), "{:?}", out.warnings);
}

#[test]
fn borders_keep_their_thickness_in_corners() {
    let black = [0, 0, 0, 255];
    let block = |more: Value| {
        let mut b = json!({ "type": "block", "width": "60pt", "height": "60pt" });
        for (k, v) in more.as_object().unwrap() {
            b[k] = v.clone();
        }
        small(json!([{ "type": "pad", "padding": "20pt", "content": [b] }]))
    };
    // The radius is that of the outer edge: the line is 10 points thick also
    // half way round the corner, 5 of them outside the box.
    let s = block(json!({ "stroke": "10pt + black", "radius": "20pt" }));
    s.near(16, 16, WHITE);
    s.near(23, 23, black);
    s.near(27, 27, black);
    s.near(30, 30, WHITE);
    s.near(50, 15, black);
    s.near(50, 26, WHITE);
    // Sides that differ meet at the diagonal.
    let s = block(json!({ "radius": "20pt",
        "stroke": { "top": "10pt + #ff0000", "left": "10pt + #0000ff", "rest": "none" } }));
    s.near(28, 20, [255, 0, 0, 255]);
    s.near(20, 28, [0, 0, 255, 255]);
    s.near(50, 80, WHITE);
    // Content is cut off at the inner edge, also where one side has no line.
    let s = block(
        json!({ "stroke": { "left": "10pt + #0000ff" }, "clip": true, "radius": "10pt",
        "content": [{ "type": "rect", "width": "90pt", "height": "90pt", "stroke": "none", "fill": "black" }] }),
    );
    s.near(22, 50, [0, 0, 255, 255]);
    s.near(40, 50, black);
    s.near(79, 50, black);
    s.near(81, 50, WHITE);
    s.near(79, 21, WHITE);
    // Any mixture can be drawn.
    for radius in [
        json!(0),
        json!("3pt"),
        json!("500pt"),
        json!({ "top-left": "40pt" }),
    ] {
        for stroke in [
            json!({ "top": "1pt", "bottom": { "thickness": "30pt", "dash": "dotted" } }),
            json!({ "x": "90pt + red", "top": "0pt" }),
            json!({ "left": "1pt", "right": "2pt", "top": "3pt", "bottom": "4pt" }),
        ] {
            block(json!({ "stroke": stroke, "radius": radius, "clip": true,
                "content": [{ "type": "circle", "radius": "3pt" }] }));
        }
    }
}

#[test]
fn patterns_of_lines() {
    let dark = |dash: Value| -> Vec<bool> {
        let s = small(line(
            "M10 20 L90 20",
            json!({ "thickness": "4pt", "dash": dash }),
        ));
        (0..100).map(|x| s.at(x, 20)[0] < 128).collect()
    };
    // A dot is as long as the line is thick.
    let dots = dark(json!(["dot", "6pt"]));
    for (i, on) in dots.iter().enumerate().take(90).skip(10) {
        assert_eq!(*on, (i - 10) % 10 < 4, "{i}");
    }
    // The phase is where in the pattern the line begins.
    let moved = dark(json!({ "array": ["dot", "6pt"], "phase": "4pt" }));
    assert!(!moved[10] && !moved[15] && moved[16]);
    let named = dark(json!("loosely-dotted"));
    assert!(named[10] && named[13] && !named[14] && !named[17] && named[18]);
    for name in [
        "solid",
        "dashed",
        "densely-dash-dotted",
        "loosely-dash-dotted",
    ] {
        assert!(dark(json!(name))[10], "{name}");
    }
    let wrong = json!({ "medu": 1, "content": line("M0 0 L9 9", json!({ "dash": ["point"] })) });
    assert!(medu::parse(&wrong.to_string(), &Limits::default()).is_err());
}

#[test]
fn boxes_take_the_room_a_line_has_left() {
    let bar = |width: &str, color: &str| json!({ "type": "box", "width": width, "height": "10pt", "fill": color });
    let s = small(json!([[
        bar("20pt", "red"),
        bar("1fr", "blue"),
        bar("3fr", "black")
    ]]));
    let (red, blue, black) = ([255, 65, 54, 255], [0, 116, 217, 255], [0, 0, 0, 255]);
    s.near(10, 5, red);
    s.near(21, 5, blue);
    s.near(39, 5, blue);
    s.near(41, 5, black);
    s.near(99, 5, black);
}

#[test]
fn content_repeats_as_a_tile() {
    let dot = json!([{ "type": "rect", "width": "10pt", "height": "10pt", "stroke": "none", "fill": "#ff0000" }]);
    let s = small(json!([rect(json!({ "tile": dot, "gap": "10pt" }))]));
    for (x, y) in [(5, 5), (25, 5), (45, 25), (5, 45)] {
        s.near(x, y, [255, 0, 0, 255]);
    }
    for (x, y) in [(15, 5), (5, 15), (15, 15), (65, 5)] {
        s.near(x, y, WHITE);
    }
    // Letters are whole: the ink of one of them is as high as outside.
    let ink = |s: &Shot, to: usize| {
        let dark = |y: &usize| (0..70).any(|x| s.at(x, *y)[0] < 100);
        (0..to).filter(dark).count()
    };
    let letter = json!({ "type": "paragraph", "size": "30pt", "text": "Áj" });
    let room = json!({ "type": "block", "inset": "20pt", "content": [letter] });
    let plain = small(json!([room]));
    let tiled = small(
        json!([{ "type": "rect", "width": "100pt", "height": "100pt", "stroke": "none",
        "fill": { "tile": [letter], "width": "100pt", "height": "100pt" } }]),
    );
    assert!(ink(&plain, 100) > 20);
    assert!(ink(&tiled, 100).abs_diff(ink(&plain, 100)) <= 1);
    // The same in SVG and PDF, as something to be repeated.
    let doc =
        json!({ "medu": 1, "content": [rect(json!({ "tile": dot, "gap": "1mm", "angle": 30 }))] });
    assert!(svg(&doc, &FontBook::new()).contains("<pattern"));
    let out = medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default()).unwrap();
    assert!(out.warnings.is_empty() && out.pdf.len() > 500);
}

#[test]
fn tiles_hold_nothing_that_counts_and_no_other_tiles() {
    let inner = json!({ "tile": ["b"] });
    for tile in [
        json!([{ "type": "heading", "text": "a" }]),
        json!([["a", { "type": "footnote", "content": "b" }]]),
        json!([rect(inner)]),
    ] {
        let doc = json!({ "medu": 1, "content": [rect(json!({ "tile": tile }))] });
        let done = pages(&doc, &options(72.0), &FontBook::new(), &Limits::default());
        assert!(done.is_err(), "{tile}");
    }
    for wrong in [
        json!({ "gap": "-1pt" }),
        json!({ "width": "2em" }),
        json!({ "height": "9000pt" }),
    ] {
        let mut fill = wrong.clone();
        fill["tile"] = json!(["a"]);
        let doc = json!({ "medu": 1, "content": [rect(fill)] });
        assert!(
            medu::parse(&doc.to_string(), &Limits::default()).is_err(),
            "{wrong}"
        );
    }
}

fn base64(data: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in data.chunks(3) {
        let n = (0..3).fold(0_u32, |n, i| n << 8 | u32::from(*part.get(i).unwrap_or(&0)));
        for i in 0..4 {
            out.push(if i <= part.len() {
                char::from(SIGNS[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// Cameras store a photo as they were held and say how it is to be turned.
#[test]
fn photos_stand_upright() {
    let colors: Vec<[u8; 3]> = (0..6).map(|i| [40 * i, 255 - 40 * i, 120]).collect();
    for turn in 1..=8_u8 {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, 3, 2);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([turn, 0, 0, 0, 0, 0, 0, 0]);
        writer
            .write_chunk(png::chunk::ChunkType(*b"eXIf"), &exif)
            .unwrap();
        writer.write_image_data(&colors.concat()).unwrap();
        writer.finish().unwrap();
        let (w, h) = if turn >= 5 { (2, 3) } else { (3, 2) };
        let doc = json!({ "medu": 1,
            "page": { "width": format!("{}pt", w * 10), "height": format!("{}pt", h * 10), "margin": "0pt" },
            "content": [{ "type": "image", "alt": "x", "scaling": "pixelated", "width": "100%",
                "src": format!("data:image/png;base64,{}", base64(&file)) }] });
        let files = pages(&doc, &options(72.0), &FontBook::new(), &Limits::default());
        let shot = shot(&files.unwrap()[0]);
        for (x, y) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
            let (column, row) = match turn {
                1 => (x, y),
                2 => (2 - x, y),
                3 => (2 - x, 1 - y),
                4 => (x, 1 - y),
                5 => (y, x),
                6 => (y, 1 - x),
                7 => (2 - y, 1 - x),
                _ => (2 - y, x),
            };
            let [r, g, b] = colors[row * 3 + column];
            shot.near(x * 10 + 5, y * 10 + 5, [r, g, b, 255]);
        }
    }
}

/// A photo of 8 x 8 pixels of the colour 200, 120, 60. Behind its size stands
/// what is given.
fn flat_jpeg(behind_size: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    out.extend([8; 64]);
    // Brightness and two colours, each by itself.
    out.extend([0xff, 0xc0, 0, 17, 8, 0, 8, 0, 8, 3]);
    out.extend([1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
    out.extend(behind_size);
    // Codes of one and two bits for numbers of four and six bits, and one
    // that says that nothing follows.
    out.extend([0xff, 0xc4, 0, 21, 0, 1, 1]);
    out.extend([0; 14]);
    out.extend([4, 6]);
    out.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
    out.extend([0; 15]);
    out.push(0);
    out.extend([0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
    out.extend([0x4a, 0x4d, 0x5a, 0xff, 0xd9]);
    out
}

/// A photo whose file does not keep to the rules is shown like any other, and
/// its notes stay out of the document all the same.
#[test]
fn notes_of_irregular_photos_stay_out_of_the_document() {
    let plain = flat_jpeg(b"");
    let note = b"\xff\xe1\0\x15Exif\0\0GPS 52.5 13.4";
    let strays: [&[u8]; 4] = [b"", b"\0", b"\0\0", b"\xff\x02\0\0"];
    for stray in strays {
        let photo = flat_jpeg(&[stray, &note[..]].concat());
        let (shot, warnings) = drawn(&photo);
        assert!(warnings.is_empty(), "{stray:x?}: {warnings:?}");
        shot.near(5, 5, [200, 120, 60, 255]);
        let pdf = as_pdf(&photo, &json!({}));
        assert!(!holds(&pdf, "GPS"), "{stray:x?}");
        // The file in the document is the regular one.
        assert!(pdf.windows(plain.len()).any(|w| w == plain), "{stray:x?}");
    }
}

/// A PNG file of one row, with a profile if there is one.
fn with_profile(profile: Option<&[u8]>, kind: png::ColorType, bytes: &[u8]) -> Vec<u8> {
    let mut file = Vec::new();
    let width = bytes.len() / kind.samples();
    let mut info = png::Info::with_size(width as u32, 1);
    info.color_type = kind;
    info.bit_depth = png::BitDepth::Eight;
    info.icc_profile = profile.map(|p| p.to_vec().into());
    let mut writer = png::Encoder::with_info(&mut file, info)
        .unwrap()
        .write_header()
        .unwrap();
    writer.write_image_data(bytes).unwrap();
    writer.finish().unwrap();
    file
}

fn picture_doc(pdf: &Value) -> String {
    json!({ "medu": 1, "pdf": pdf, "info": { "title": "x", "date": "2026-01-01" }, "lang": "en",
        "page": { "width": "20pt", "height": "10pt", "margin": "0pt" },
        "content": [{ "type": "image", "alt": "x", "scaling": "pixelated", "width": "100%",
            "src": "a" }] })
    .to_string()
}

/// What comes out for a picture: pixels, and the warnings.
fn drawn(picture: &[u8]) -> (Shot, Vec<String>) {
    let mut files = Files::new();
    files.insert("a", picture.to_vec());
    let (json, fonts) = (picture_doc(&json!({})), FontBook::new());
    let limits = Limits::default();
    let input = Input {
        json: &json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let mut out = Vec::new();
    let done = medu::render_pages(&input, &options(72.0), &mut |_, _, file| {
        out.push(file);
        Ok(())
    });
    (shot(&out[0]), done.unwrap().warnings)
}

fn as_pdf(picture: &[u8], pdf: &Value) -> Vec<u8> {
    let mut files = Files::new();
    files.insert("a", picture.to_vec());
    let (json, fonts, limits) = (picture_doc(pdf), FontBook::new(), Limits::default());
    medu::render(&Input {
        json: &json,
        data: None,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    })
    .unwrap()
    .pdf
}

fn holds(file: &[u8], part: &str) -> bool {
    file.windows(part.len()).any(|w| w == part.as_bytes())
}

/// A colour of Display P3 in sRGB, by the rules of both.
fn p3_in_srgb(c: [u8; 3]) -> [u8; 4] {
    let light = c.map(|v| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let matrix = [
        [1.224_94, -0.224_94, 0.0],
        [-0.042_06, 1.042_06, 0.0],
        [-0.019_64, -0.078_64, 1.098_28],
    ];
    let [r, g, b] = matrix.map(|row: [f64; 3]| {
        let v: f64 = row.iter().zip(light).map(|(a, b)| a * b).sum();
        let v = v.clamp(0.0, 1.0);
        let v = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (v * 255.0).round() as u8
    });
    [r, g, b, 255]
}

#[test]
fn colours_follow_the_profile_of_a_picture() {
    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    let colors = [[200, 120, 60], [60, 160, 220]];
    let file = with_profile(Some(&p3), png::ColorType::Rgb, &colors.concat());
    let (shot, warnings) = drawn(&file);
    assert!(warnings.is_empty(), "{warnings:?}");
    for (x, c) in [(5, colors[0]), (15, colors[1])] {
        assert!(p3_in_srgb(c)[2].abs_diff(c[2]) > 4);
        shot.near(x, 5, p3_in_srgb(c));
    }
    // A grey one, whose middle is darker than that of the web.
    let grey = moxcms::ColorProfile::new_gray_with_gamma(3.0)
        .encode()
        .unwrap();
    let file = with_profile(Some(&grey), png::ColorType::Grayscale, &[0, 128]);
    let (shot, warnings) = drawn(&file);
    assert!(warnings.is_empty(), "{warnings:?}");
    let light = (128.0_f64 / 255.0).powi(3);
    let v = ((1.055 * light.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8;
    shot.near(5, 5, [0, 0, 0, 255]);
    shot.near(15, 5, [v, v, v, 255]);
}

#[test]
fn a_profile_that_is_no_good_is_left_out() {
    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    let grey = moxcms::ColorProfile::new_gray_with_gamma(2.2)
        .encode()
        .unwrap();
    let c = [200, 120, 60];
    let huge = vec![0; 5_000_000];
    let mut future = p3.clone();
    future[8] = 5;
    let mut lab = p3.clone();
    lab[20..24].copy_from_slice(b"Lab ");
    for (profile, why) in [
        (&p3[..200], "its length is wrong"),
        (&lab[..], "it is of a kind that is not read"),
        (&grey[..], "it is not for RGB colours"),
        (&huge[..], "it is too large"),
        (&future[..], "its version is not known"),
    ] {
        let file = with_profile(Some(profile), png::ColorType::Rgb, &c);
        let (shot, warnings) = drawn(&file);
        assert_eq!(
            warnings,
            [format!(
                "the colour profile of the picture \"a\" is left out: {why}"
            )]
        );
        shot.near(5, 5, [c[0], c[1], c[2], 255]);
        // Nothing of it is left in the PDF either.
        let plain = with_profile(None, png::ColorType::Rgb, &c);
        assert_eq!(as_pdf(&file, &json!({})), as_pdf(&plain, &json!({})));
    }
}

/// Who reads a file later must not find another profile than the one that was
/// looked at.
#[test]
fn a_file_holds_the_one_profile_that_was_read() {
    let mut p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    p3[9] = 0x40;
    let c = [200, 120, 60];
    let png = with_profile(Some(&p3), png::ColorType::Rgb, &c);
    let plain = with_profile(None, png::ColorType::Rgb, &c);
    let none = as_pdf(&plain, &json!({}));
    let at = png.windows(4).position(|w| w == b"iCCP").unwrap() - 4;
    let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize + 12;
    let mut twice = png.clone();
    twice.splice(at..at, png[at..at + len].to_vec());
    let mut damaged = png.clone();
    damaged[at + len - 1] ^= 1;
    for (file, why) in [(twice, "there are several"), (damaged, "it is damaged")] {
        let (shot, warnings) = drawn(&file);
        assert!(warnings[0].ends_with(why), "{warnings:?}");
        shot.near(5, 5, [c[0], c[1], c[2], 255]);
        assert_eq!(as_pdf(&file, &json!({})), none);
    }
    // What stands behind its end stays behind.
    let mut long = p3.clone();
    long.extend(b"a secret");
    let file = with_profile(Some(&long), png::ColorType::Rgb, &c);
    assert!(drawn(&file).1.is_empty());
    assert_eq!(as_pdf(&file, &json!({})), as_pdf(&png, &json!({})));

    // In a WebP file it has a place, and the file says whether there is one.
    let mut webp = Vec::new();
    let mut encoder = image_webp::WebPEncoder::new(&mut webp);
    encoder.set_icc_profile(p3.clone());
    encoder
        .encode(&c, 1, 1, image_webp::ColorType::Rgb8)
        .unwrap();
    assert!(drawn(&webp).1.is_empty());
    let mut unsaid = webp.clone();
    unsaid[20] &= !0x20;
    let mut behind = Vec::new();
    image_webp::WebPEncoder::new(&mut behind)
        .encode(&c, 1, 1, image_webp::ColorType::Rgb8)
        .unwrap();
    behind.extend(b"ICCP");
    behind.extend((p3.len() as u32).to_le_bytes());
    behind.extend(&p3);
    for file in [unsaid, behind] {
        let (shot, warnings) = drawn(&file);
        assert!(
            warnings[0].ends_with("it stands where none belongs"),
            "{warnings:?}"
        );
        shot.near(5, 5, [c[0], c[1], c[2], 255]);
        assert!(!holds(&as_pdf(&file, &json!({})), "/ICCBased"));
    }
}

#[test]
fn profiles_go_into_a_pdf_that_knows_them() {
    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    let mut newer = p3.clone();
    newer[9] = 0x40;
    for profile in [p3, newer] {
        let file = with_profile(Some(&profile), png::ColorType::Rgb, &[200, 120, 60]);
        for version in ["1.5", "1.6", "1.7", "2.0"] {
            let pdf = as_pdf(&file, &json!({ "version": version }));
            assert!(holds(&pdf, "/ICCBased"), "{version}");
        }
        // This one is older than the profile: the pixels are changed.
        let old = as_pdf(&file, &json!({ "version": "1.4" }));
        assert!(!holds(&old, "/ICCBased"));
        let [r, g, b, _] = p3_in_srgb([200, 120, 60]);
        let plain = with_profile(None, png::ColorType::Rgb, &[r, g, b]);
        assert_eq!(
            old.len(),
            as_pdf(&plain, &json!({ "version": "1.4" })).len()
        );
    }
}

#[test]
fn webp_files_have_profiles_too() {
    let webp = |profile: &[u8]| {
        let mut file = Vec::new();
        let mut encoder = image_webp::WebPEncoder::new(&mut file);
        encoder.set_icc_profile(profile.to_vec());
        encoder
            .encode(&[200, 120, 60], 1, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        file
    };
    let mut p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    p3[9] = 0x40;
    let (shot, warnings) = drawn(&webp(&p3));
    assert!(warnings.is_empty(), "{warnings:?}");
    shot.near(5, 5, p3_in_srgb([200, 120, 60]));
    assert!(holds(&as_pdf(&webp(&p3), &json!({})), "/ICCBased"));
    let broken = webp(&p3[..200]);
    let (shot, warnings) = drawn(&broken);
    assert_eq!(warnings.len(), 1);
    shot.near(5, 5, [200, 120, 60, 255]);
    assert!(!holds(&as_pdf(&broken, &json!({})), "/ICCBased"));
}

#[test]
fn damaged_profiles_never_crash() {
    let mut seed = 7_u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % n
    };
    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    for _ in 0..300 {
        let mut profile = p3.clone();
        for _ in 0..4 {
            let at = next(profile.len());
            profile[at] = next(256) as u8;
        }
        let file = with_profile(Some(&profile), png::ColorType::Rgb, &[200, 120, 60]);
        drawn(&file);
        as_pdf(&file, &json!({ "standard": "a-2b" }));
    }
}

/// The profile that Medu brings along, as if it were one of the document.
fn press() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/profiles/CGATS001Compat-v2-micro.icc"
    );
    std::fs::read(path).unwrap()
}

fn printed(profile: Option<&[u8]>, pdf: &Value) -> Value {
    let mut pdf = pdf.clone();
    if let Some(profile) = profile {
        let text = base64(profile);
        pdf["cmyk_profile"] = format!("data:application/octet-stream;base64,{text}").into();
    }
    json!({ "medu": 1, "info": { "date": "2026-01-31" }, "pdf": pdf,
        "page": { "width": 100, "height": 100, "margin": 0 },
        "content": [
            { "type": "rect", "width": 100, "height": 50, "above": 0, "below": 0, "fill": "cmyk(100%, 0%, 0%, 0%)" },
            { "type": "rect", "width": 100, "height": 50, "above": 0, "below": 0, "fill":
                { "gradient": "linear", "stops": ["cmyk(100%, 0%, 0%, 0%)", "cmyk(0%, 0%, 100%, 0%)"] } }
        ] })
}

#[test]
fn colours_for_print_look_like_print() {
    let options = PageOptions {
        format: PageFormat::Png { ppi: 72.0 },
        ..PageOptions::default()
    };
    let limits = Limits::default();
    let fonts = FontBook::new();
    let own = press();
    for profile in [None, Some(&own[..])] {
        let files = pages(&printed(profile, &json!({})), &options, &fonts, &limits).unwrap();
        let shot = shot(&files[0]);
        shot.near(50, 25, [0, 174, 239, 255]);
        // Half of both inks is not the mean of the two colours.
        shot.near(50, 75, [130, 203, 156, 255]);
    }
}

#[test]
fn archives_hold_colours_for_print_with_a_profile() {
    let set =
        |doc: &Value| medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default());
    let archive = json!({ "standard": "a-2b" });
    let why = set(&printed(None, &archive)).unwrap_err().to_string();
    assert!(why.contains("cmyk_profile"), "{why}");
    assert!(set(&printed(Some(&press()), &archive)).is_ok());
    assert!(set(&printed(Some(b"no profile"), &archive)).is_err());
    let rgb = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    assert!(set(&printed(Some(&rgb), &archive)).is_err());
}

#[test]
fn damaged_press_profiles_never_crash() {
    let mut seed = 11_u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % n
    };
    let whole = press();
    let options = PageOptions {
        format: PageFormat::Png { ppi: 10.0 },
        ..PageOptions::default()
    };
    for i in 0..300 {
        let mut profile = whole.clone();
        for _ in 0..4 {
            // Most of it are numbers; what is in front says how to read them.
            let at = next(if i % 2 == 0 { 700 } else { profile.len() });
            profile[at] = next(256) as u8;
        }
        let doc = printed(Some(&profile), &json!({}));
        let _ = pages(&doc, &options, &FontBook::new(), &Limits::default());
    }
}
