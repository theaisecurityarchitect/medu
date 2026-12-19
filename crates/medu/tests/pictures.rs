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
    let font = book.select("Libertinus Serif", 400, false).unwrap();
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
    let font = book.select("Libertinus Serif", 400, false).unwrap();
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
        let doc: Value = serde_json::from_str(block.split("```").next().unwrap()).unwrap();
        svg(&doc, &fonts);
        for file in pages(&doc, &options(30.0), &fonts, &Limits::default()).unwrap() {
            assert!(shot(&file).width > 10);
        }
    }
}
