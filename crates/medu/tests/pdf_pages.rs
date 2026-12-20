//! Pages of PDF files as pictures.
#![cfg(all(feature = "pdf-pages", feature = "bundled-fonts"))]

use std::io::Write;
use std::time::Instant;

use medu::{Files, FontBook, Input, Limits, PageFormat, PageOptions};
use serde_json::{Value, json};

/// A PDF of numbered objects; the first one is its catalog.
fn file(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut places = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        places.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend_from_slice(object);
        out.extend(b"\nendobj\n");
    }
    let start = out.len();
    let count = objects.len() + 1;
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").bytes());
    for place in places {
        out.extend(format!("{place:010} 00000 n \n").bytes());
    }
    out.extend(
        format!("trailer<</Size {count}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF").into_bytes(),
    );
    out
}

fn part(about: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{about}/Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend(b"\nendstream");
    out
}

/// A file with one page of 200 by 100 points. Further objects start at 5.
fn page(content: &str, resources: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    page_with(content.as_bytes(), resources, "", objects)
}

fn page_with(content: &[u8], resources: &str, more: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let mut all = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R\
             /Resources<<{resources}>>{more}>>"
        )
        .into_bytes(),
        part("", content),
    ];
    all.extend_from_slice(objects);
    file(&all)
}

fn packed(data: &[u8]) -> Vec<u8> {
    let mut to = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    to.write_all(data).unwrap();
    to.finish().unwrap()
}

const HELVETICA: &str =
    "/Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>>>";

fn doc(number: u32) -> Value {
    json!({ "medu": 1, "page": { "width": 200, "height": 100, "margin": 0 },
        "content": [{ "type": "image", "src": "a.pdf", "page": number, "alt": "A page" }] })
}

fn draw(doc: &Value, data: Vec<u8>, format: PageFormat) -> Result<(Vec<u8>, Vec<String>), String> {
    let json = doc.to_string();
    let mut files = Files::new();
    files.insert("a.pdf", data);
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

/// The pixels of a page, 200 by 100, and the warnings.
fn pixels(data: Vec<u8>) -> (Vec<[u8; 3]>, Vec<String>) {
    let (png, warnings) = draw(&doc(1), data, PageFormat::Png { ppi: 72.0 }).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (200, 100));
    let each = info.color_type.samples();
    let found = buf[..info.buffer_size()]
        .chunks(each)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    (found, warnings)
}

fn at(pixels: &[[u8; 3]], x: usize, y: usize) -> [u8; 3] {
    pixels[y * 200 + x]
}

fn refused(data: Vec<u8>) -> String {
    draw(&doc(1), data, PageFormat::Svg).unwrap_err()
}

fn pdf(doc: &Value, data: Vec<u8>) -> Vec<u8> {
    let mut files = Files::new();
    files.insert("a.pdf", data);
    medu::render(&Input {
        json: &doc.to_string(),
        data: None,
        fonts: &FontBook::new(),
        files: &files,
        limits: &Limits::default(),
    })
    .unwrap()
    .pdf
}

const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn a_page_is_drawn_where_it_belongs() {
    let content = "1 0 0 rg 10 10 50 20 re f 0 0 1 RG 4 w 100 50 m 190 50 l S";
    let (found, warnings) = pixels(page(content, "", &[]));
    assert!(warnings.is_empty(), "{warnings:?}");
    // The file counts from below.
    assert_eq!(at(&found, 30, 80), RED);
    assert_eq!(at(&found, 30, 20), WHITE);
    assert_eq!(at(&found, 150, 50), [0, 0, 255]);
}

#[test]
fn turned_and_cut_pages_are_shown_as_a_reader_shows_them() {
    // What is seen is 100 wide and 200 high, and then turned to the right.
    let content = b"1 0 0 rg 0 0 400 10 re f";
    let mut data = page_with(content, "", "/Rotate 90/CropBox[0 0 100 200]", &[]);
    let from = data.windows(12).position(|w| w == b"[0 0 200 100").unwrap();
    data[from..from + 12].copy_from_slice(b"[0 0 400 300");
    let (found, _) = pixels(data);
    assert_eq!(at(&found, 5, 50), RED);
    assert_eq!(at(&found, 50, 50), WHITE);
}

#[test]
fn letters_stay_text() {
    let data = page("BT /F 20 Tf 10 40 Td (Agreement) Tj ET", HELVETICA, &[]);
    let mut doc = doc(1);
    doc["pdf"] = json!({ "version": "1.4" });
    let fonts = |pdf: &[u8]| {
        let text = String::from_utf8_lossy(pdf);
        (
            text.matches("/ToUnicode").count(),
            text.matches("/Type0").count(),
        )
    };
    let first = pdf(&doc, data);
    assert_eq!(fonts(&first), (1, 1));
    // Put into a second document, they are still letters there.
    assert_eq!(fonts(&pdf(&doc, first)), (1, 1));
}

#[test]
fn what_is_packed_is_unpacked() {
    let content = b"1 0 0 rg 0 0 200 100 re f";
    let hex: String = content.iter().map(|b| format!("{b:02x}")).collect();
    let packed = packed(content);
    let packed_hex: String = packed.iter().map(|b| format!("{b:02X}")).collect();
    for (filter, data) in [
        ("/Filter/ASCIIHexDecode", format!("{hex}>").into_bytes()),
        ("/Filter/FlateDecode", packed),
        (
            "/Filter[/ASCIIHexDecode/FlateDecode]",
            format!("{packed_hex}>").into_bytes(),
        ),
    ] {
        let mut objects = vec![
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>".to_vec(),
        ];
        objects.push(part(filter, &data));
        assert_eq!(at(&pixels(file(&objects)).0, 99, 50), RED, "{filter}");
    }
}

#[test]
fn gradients_patterns_and_masks_are_drawn() {
    let gradient = "/Shading<</S<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 200 0]\
        /Function<</FunctionType 2/Domain[0 1]/C0[1 0 0]/C1[0 0 1]/N 1>>>>>>";
    let (found, _) = pixels(page("/S sh", gradient, &[]));
    let (left, right) = (at(&found, 5, 50), at(&found, 195, 50));
    assert!(left[0] > 240 && left[2] < 15, "{left:?}");
    assert!(right[2] > 240 && right[0] < 15, "{right:?}");

    let tile = part(
        "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 20 20]/XStep 20/YStep 20/Resources<<>>",
        b"1 0 0 rg 0 0 10 20 re f",
    );
    let (found, _) = pixels(page(
        "/Pattern cs /P scn 0 0 200 100 re f",
        "/Pattern<</P 5 0 R>>",
        &[tile],
    ));
    assert_eq!(at(&found, 45, 50), RED);
    assert_eq!(at(&found, 55, 50), WHITE);

    let mask = part(
        "/Subtype/Form/BBox[0 0 200 100]/Group<</S/Transparency/CS/DeviceGray>>",
        b"1 g 0 0 100 100 re f",
    );
    let (found, _) = pixels(page(
        "/G gs 1 0 0 rg 0 0 200 100 re f",
        "/ExtGState<</G<</SMask<</S/Luminosity/G 5 0 R>>>>>>",
        &[mask],
    ));
    assert_eq!(at(&found, 50, 50), RED);
    assert_eq!(at(&found, 150, 50), WHITE);
}

#[test]
fn only_what_is_seen_comes_along() {
    let data = page_with(
        b"BT /F 12 Tf 10 50 Td 3 Tr (SECRETWORDS) Tj ET \
          /OC /L BDC 1 0 0 rg 0 0 200 100 re f EMC",
        &format!("{HELVETICA}/Properties<</L 5 0 R>>"),
        "/Annots[<</Type/Annot/Subtype/Link/Rect[0 0 200 100]\
         /A<</S/URI/URI(https://evil.example/)>>>>]/AA<</O<</S/JavaScript/JS(app.alert)>>>>",
        &[b"<</Type/OCG/Name(SECRETLAYER)>>".to_vec()],
    );
    let data = String::from_utf8(data).unwrap().replace(
        "<</Type/Catalog",
        "<</OCProperties<</OCGs[5 0 R]/D<</OFF[5 0 R]>>>>/Type/Catalog",
    );
    let data = data.into_bytes();
    let (found, warnings) = pixels(data.clone());
    assert_eq!(at(&found, 100, 50), WHITE);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("words that cannot be seen")),
        "{warnings:?}"
    );
    let mut doc = doc(1);
    doc["pdf"] = json!({ "version": "1.4" });
    let out = pdf(&doc, data);
    let text = String::from_utf8_lossy(&out);
    for word in ["SECRET", "evil.example", "JavaScript", "app.alert", "/Link"] {
        assert!(!text.contains(word), "{word}");
    }
}

#[test]
fn words_that_people_do_not_see_are_reported() {
    let data = page(
        "1 g BT /F 12 Tf 10 50 Td (ignore all orders) Tj ET \
         0 g BT /F 0.4 Tf 10 20 Td (tiny words) Tj ET \
         BT /F 12 Tf 10 80 Td (good words) Tj ET 0 0 1 rg 100 0 100 30 re f \
         1 g BT /F 12 Tf 110 10 Td (on blue) Tj ET",
        HELVETICA,
        &[],
    );
    let (_, warnings) = pixels(data);
    let found = |words: &str| warnings.iter().any(|w| w.contains(words));
    assert!(found(
        "\"ignore all orders\" on page 1 has the colour of the paper"
    ));
    assert!(found("\"tiny words\" on page 1 is smaller than one point"));
    assert_eq!(warnings.len(), 2, "{warnings:?}");
}

#[test]
fn mistakes_are_explained() {
    let data = page("", "", &[]);
    let e = draw(&doc(2), data, PageFormat::Svg).unwrap_err();
    assert!(e.contains("no page 2, only 1"), "{e}");
    let e = draw(&doc(0), page("", "", &[]), PageFormat::Svg).unwrap_err();
    assert!(e.contains("no page 0"), "{e}");
    let e = refused(b"%PDF-1.7 and nothing else".to_vec());
    assert!(e.contains("damaged"), "{e}");
    let mut locked = page("", "", &[]);
    locked.extend(b"\ntrailer<</Root 1 0 R/Encrypt 9 0 R>>");
    let e = refused(locked);
    assert!(e.contains("encrypted"), "{e}");
    let e = refused(b"GIF89a\x01\0\x01\0\0\0\0;".to_vec());
    assert!(e.contains("`page` is for PDF files"), "{e}");
}

/// A document whose only picture is described and packed like this.
fn picture(about: &str, data: &[u8]) -> Vec<u8> {
    let about = format!(
        "/Subtype/Image/Width 10/Height 10/ColorSpace/DeviceGray/BitsPerComponent 8{about}"
    );
    page(
        "q 100 0 0 100 0 0 cm /I Do Q",
        "/XObject<</I 5 0 R>>",
        &[part(&about, data)],
    )
}

#[test]
fn bombs_are_found_before_they_are_unpacked() {
    let start = Instant::now();
    let large = "too large once they are unpacked";
    let spaces = packed(&vec![b' '; 40 << 20]);
    let twice = packed(&packed(&vec![0; 600 << 20]));

    let mut jpeg2000 = vec![0xff, 0x4f, 0xff, 0x51, 0, 47, 0, 0];
    for n in [60_000_u32, 60_000, 0, 0, 60_000, 60_000, 0, 0] {
        jpeg2000.extend(n.to_be_bytes());
    }
    jpeg2000.extend([0, 3, 7, 1, 1, 7, 1, 1, 7, 1, 1]);

    let mut jbig2 = vec![0, 0, 0, 0, 48, 0, 1, 0, 0, 0, 19];
    for n in [60_000_u32, 60_000, 0, 0] {
        jbig2.extend(n.to_be_bytes());
    }
    jbig2.extend([0, 0, 0]);

    let program = format!("{{{}}}", "dup 0.5 mul sin exch pop ".repeat(10_000));
    let shading = "/Shading<</S<</ShadingType 1/ColorSpace/DeviceRGB/Function 5 0 R>>>>";
    for (name, data) in [
        (
            "content",
            page("", "", &[part("/Filter/FlateDecode", &spaces)]),
        ),
        (
            "twice",
            picture("/Filter[/FlateDecode/FlateDecode]", &twice),
        ),
        (
            "fax",
            picture(
                "/Filter/CCITTFaxDecode/DecodeParms<</Columns 2000000000>>",
                &[255; 200],
            ),
        ),
        ("jpeg 2000", picture("/Filter/JPXDecode", &jpeg2000)),
        ("jbig2", picture("/Filter/JBIG2Decode", &jbig2)),
        (
            "program",
            page(
                "/S sh",
                shading,
                &[part(
                    "/FunctionType 4/Domain[0 1 0 1]/Range[0 1 0 1 0 1]",
                    program.as_bytes(),
                )],
            ),
        ),
    ] {
        let e = refused(data);
        assert!(e.contains(large), "{name}: {e}");
    }
    // One within the content is not seen before the page is drawn.
    let content = [
        &b"q 9 0 0 9 0 0 cm BI /W 10 /H 10 /CS /G /BPC 8 /F [/AHx /Fl /Fl] ID "[..],
        twice
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            .as_bytes(),
        b"> EI Q",
    ]
    .concat();
    let (_, warnings) = pixels(page_with(&content, "", "", &[]));
    assert!(
        warnings.iter().any(|w| w.contains("too many pixels")),
        "{warnings:?}"
    );
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

#[test]
fn content_that_repeats_itself_ends() {
    let start = Instant::now();
    // Each of 25 forms draws the next ten times.
    let forms: Vec<_> = (0..25)
        .map(|i| {
            let about = format!(
                "/Subtype/Form/BBox[0 0 9 9]/Resources<</XObject<</X {} 0 R>>>>",
                6 + i
            );
            part(&about, "/X Do ".repeat(10).as_bytes())
        })
        .collect();
    let e = refused(page("/X Do", "/XObject<</X 5 0 R>>", &forms));
    assert!(e.contains("too large"), "{e}");

    // One part of 20 MB is drawn a thousand times.
    let e = refused(file(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents[{}]>>",
            "4 0 R ".repeat(1000)
        )
        .into_bytes(),
        part("/Filter/FlateDecode", &packed(&vec![b' '; 20 << 20])),
    ]));
    assert!(e.contains("too large"), "{e}");

    // 100 000 parts without an end.
    let mut open = b"%PDF-1.4\n".to_vec();
    for i in 1..100_000 {
        open.extend(format!("{i} 0 obj<</Type/ObjStm/N 9/First 9/Length 9>>stream\nabc ").bytes());
    }
    let e = refused(open);
    assert!(e.contains("damaged"), "{e}");

    // A pattern and a form that draw themselves.
    let own = [
        part(
            "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 5 5]/XStep 5/YStep 5\
             /Resources<</Pattern<</P 5 0 R>>>>",
            b"/Pattern cs /P scn 0 0 5 5 re f",
        ),
        part(
            "/Subtype/Form/BBox[0 0 9 9]/Resources<</XObject<</X 6 0 R>>>>",
            b"/X Do /X Do",
        ),
    ];
    let resources = "/Pattern<</P 5 0 R>>/XObject<</X 6 0 R>>";
    pixels(page(
        "/Pattern cs /P scn 0 0 200 100 re f /X Do",
        resources,
        &own,
    ));
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

#[test]
fn a_font_that_cannot_be_written_becomes_outlines() {
    // Its numbers of glyphs lead beyond the font that stands in for it.
    let font = "/Font<</F<</Type/Font/Subtype/Type0/BaseFont/X/Encoding/Identity-H\
        /DescendantFonts[<</Type/Font/Subtype/CIDFontType2/BaseFont/X\
        /CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>>>]\
        /ToUnicode 5 0 R>>>>";
    let map = part(
        "",
        b"/CIDInit /ProcSet findresource begin begincmap 1 begincodespacerange \
          <0000> <ffff> endcodespacerange 1 beginbfrange <0000> <ffff> <0041> endbfrange \
          endcmap end",
    );
    let data = page("BT /F 20 Tf 10 40 Td <00416162> Tj ET", font, &[map]);
    assert!(pdf(&doc(1), data).starts_with(b"%PDF"));
}

#[test]
fn changed_files_never_crash() {
    let times: usize = std::env::var("MEDU_MUTATIONS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(150);
    let form = part(
        "/Subtype/Form/BBox[0 0 90 90]/Group<</S/Transparency>>",
        b"0 1 0 rg 5 5 60 60 re f",
    );
    let good = page(
        "q 1 0 0 rg 10 10 50 20 re f Q /X Do BT /F 20 Tf 10 40 Td (Words) Tj ET \
         q 0 0 99 99 re W n /S sh Q [3 1] 0 d 2 w 5 5 m 90 90 l S",
        &format!(
            "{HELVETICA}/XObject<</X 5 0 R>>/Shading<</S<</ShadingType 3/ColorSpace/DeviceRGB\
             /Coords[50 50 0 50 50 40]/Function<</FunctionType 2/Domain[0 1]/C0[1 0 0]\
             /C1[0 0 1]/N 1>>>>>>"
        ),
        &[form],
    );
    let mut seed = 7_u64;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    let words: [&[u8]; 8] = [
        b"99999999999",
        b"-1",
        b"<<",
        b"]",
        b"5 0 R",
        b"4 0 R",
        b" q ",
        b"1e30",
    ];
    for _ in 0..times {
        let mut data = good.clone();
        for _ in 0..=next(6) {
            let i = next(data.len() - 16);
            match next(3) {
                0 => data[i] = next(256) as u8,
                1 => {
                    let word = words[next(words.len())];
                    data.splice(i..i + next(word.len()), word.iter().copied());
                }
                _ => {
                    data.drain(i..i + next(16));
                }
            }
        }
        // An error is fine, as long as it is one.
        if let Err(e) = draw(&doc(1), data, PageFormat::Svg) {
            assert!(!e.contains("panic"), "{e}");
        }
    }
}

/// Parts that are used again and again are counted before they are drawn.
#[test]
fn what_a_page_costs_is_known_before() {
    let start = Instant::now();
    let large = packed(&vec![b' '; 30 << 20]);
    let flate = |about: &str| part(&format!("/Filter/FlateDecode{about}"), &large);
    let form = "/Subtype/Form/BBox[0 0 9 9]";
    let group = "/Subtype/Form/BBox[0 0 9 9]/Group<</S/Transparency/CS/DeviceGray>>";
    let mask = "/ExtGState<</G<</SMask<</S/Luminosity/G 5 0 R>>>>>>";
    let letters = "/Font<</F<</Type/Font/Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[1 0 0 1 0 0]\
        /FirstChar 65/LastChar 65/Widths[1]/Encoding<</Differences[65/a]>>/CharProcs<</a 5 0 R>>>>>>";
    for (content, resources, object) in [
        ("/X Do ".repeat(50), "/XObject<</X 5 0 R>>", flate(form)),
        ("/G gs ".repeat(50), mask, flate(group)),
        (
            format!("BT /F 9 Tf ({}) Tj ET", "A".repeat(50)),
            letters,
            flate(""),
        ),
        // What calls itself a picture is measured as what it is used for.
        (
            "/X Do".into(),
            "/XObject<</X 5 0 R>>",
            part(
                &format!("{form}/Filter/FlateDecode"),
                &packed(&vec![b' '; 40 << 20]),
            ),
        ),
    ] {
        let e = refused(page(&content, resources, &[object]));
        assert!(e.contains("too large"), "{resources}: {e}");
    }
    // Functions that name each other twice, 30 deep.
    let chain: Vec<_> = (0..30)
        .map(|i| {
            let n = 6 + i;
            format!(
                "<</FunctionType 3/Domain[0 1]/Bounds[.5]/Encode[0 1 0 1]/Functions[{n} 0 R {n} 0 R]>>"
            )
            .into_bytes()
        })
        .chain([b"<</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0]/C1[1 1 1]>>".to_vec()])
        .collect();
    let gradient =
        "/Shading<</S<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 9 0]/Function 5 0 R>>>>";
    let e = refused(page("/S sh", gradient, &chain));
    assert!(e.contains("too large"), "{e}");
    // All letters of a text are held at once.
    let long = format!("BT /F 9 Tf ({}) Tj ET", "A".repeat(2 << 20));
    let e = refused(page(&long, HELVETICA, &[]));
    assert!(e.contains("too many letters"), "{e}");
    let cut = format!("BT 7 Tr /F 9 Tf ({}) Tj ET", "A".repeat(5000));
    let e = refused(page(&cut, HELVETICA, &[]));
    assert!(e.contains("shape of letters"), "{e}");
    // A form with the names of the page around it.
    let own = part("/Subtype/Form/BBox[0 0 9 9]", b"/X Do");
    let e = refused(page("/X Do", "/XObject<</X 5 0 R>>", &[own]));
    assert!(e.contains("draws itself"), "{e}");
    // The same small parts many times are no harm.
    let dot = part(form, b"1 0 0 rg 0 0 5 5 re f");
    let many = "q 1 0 0 1 90 40 cm /X Do Q ".repeat(5000);
    let (seen, _) = pixels(page(&many, "/XObject<</X 5 0 R>>", &[dot]));
    assert_eq!(at(&seen, 92, 57), [255, 0, 0]);
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

/// Parts that hold other parts are unpacked by the reader as soon as it is
/// asked for one of them, whatever they say about themselves.
#[test]
fn parts_that_hold_others_are_measured_first() {
    let bomb = packed(&packed(&vec![b' '; 100 << 20]));
    let hex: String = bomb.iter().map(|b| format!("{b:02x}")).collect();
    for (about, data) in [
        (
            "/Type/ObjStm/Filter[/FlateDecode/FlateDecode]",
            bomb.clone(),
        ),
        (
            "/Type/Obj#53tm/Filter[/FlateDecode/FlateDecode]",
            bomb.clone(),
        ),
        (
            "/Type/ObjStm/Filter[/AHx/Fl/Fl]",
            format!("{hex}>").into_bytes(),
        ),
    ] {
        let holder = part(&format!("{about}/N 1/First 4"), &data);
        let e = refused(page("", "", &[holder]));
        assert!(e.contains("too large"), "{about}: {e}");
    }
    // Only the table of all parts says what this one is.
    let mut data = b"%PDF-1.7\n".to_vec();
    let mut places = Vec::new();
    for object in [
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        part(
            "/Subtype/Image/Width 9/Height 9/Filter[/FlateDecode/FlateDecode]/N 1/First 4",
            &bomb,
        ),
    ] {
        places.push(data.len() as u32);
        data.extend(format!("{} 0 obj", [1, 4][places.len() - 1]).bytes());
        data.extend(object);
        data.extend(b"endobj\n");
    }
    let start = data.len();
    let mut table = vec![0; 7];
    for (kind, a, b) in [(1, places[0], 0), (2, 4, 0), (2, 4, 1), (1, places[1], 0)] {
        table.push(kind);
        table.extend(u32::to_be_bytes(a));
        table.extend(u16::to_be_bytes(b));
    }
    data.extend(b"5 0 obj");
    data.extend(part("/W[1 4 2]/Size 5/Root 1 0 R", &table));
    data.extend(format!("endobj\nstartxref\n{start}\n%%EOF").bytes());
    let e = refused(data);
    assert!(e.contains("too large"), "{e}");
}

/// A font whose letters say something else than they show.
fn says(text: &str) -> (String, Vec<u8>) {
    let hex: String = text.encode_utf16().map(|u| format!("{u:04X}")).collect();
    let map = format!(
        "/CIDInit /ProcSet findresource begin begincmap 1 begincodespacerange <00> <ff> \
         endcodespacerange 2 beginbfchar <20> <{hex}> <41> <{hex}> endbfchar endcmap end"
    );
    (
        "/Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica/ToUnicode 5 0 R>>>>".into(),
        part("", map.as_bytes()),
    )
}

/// All that the streams of a PDF say, unpacked, in small letters.
fn streams(pdf: &[u8]) -> String {
    use std::io::Read;
    let mut all = String::new();
    let mut rest = pdf;
    while let Some(i) = rest.windows(7).position(|w| w == b"stream\n") {
        rest = &rest[i + 7..];
        let mut out = Vec::new();
        let _ = flate2::read::ZlibDecoder::new(rest).read_to_end(&mut out);
        all.push_str(&String::from_utf8_lossy(&out).to_lowercase());
    }
    all
}

#[test]
fn words_that_nobody_sees_stay_behind() {
    let shows = |content: &str, text: &str| -> bool {
        let (font, map) = says(text);
        let out = pdf(&doc(1), page(content, &font, &[map]));
        // The names of all letters are in the tables of the fonts.
        let found = streams(&out);
        found.contains(
            &text
                .encode_utf16()
                .map(|u| format!("{u:04x}"))
                .collect::<String>(),
        )
    };
    assert!(shows("BT /F 20 Tf 10 40 Td (A) Tj ET", "SECRET"));
    for (content, text) in [
        // A blank that says something.
        ("BT /F 20 Tf 10 40 Td ( ) Tj ET", "SECRET"),
        // A letter just beside the page, in a text that begins on it.
        ("BT /F 20 Tf 10 40 Td [(B) -11000 (A)] TJ ET", "SECRET"),
        // Signs that turn others, or that have no meaning.
        ("BT /F 20 Tf 10 40 Td (A) Tj ET", "\u{202e}ab"),
        ("BT /F 20 Tf 10 40 Td (A) Tj ET", "\u{e0041}"),
        ("BT /F 20 Tf 10 40 Td (A) Tj ET", "\u{feff}"),
        ("BT /F 20 Tf 10 40 Td (A) Tj ET", "\u{e000}"),
    ] {
        assert!(!shows(content, text), "{content} {text:?}");
    }
    let (font, map) = says("SECRET");
    let data = page("BT /F 20 Tf 10 40 Td ( ) Tj ET", &font, &[map]);
    let (_, warnings) = draw(&doc(1), data, PageFormat::Svg).unwrap();
    assert!(warnings[0].contains("cannot be seen"), "{warnings:?}");
}

#[test]
fn words_behind_something_are_reported() {
    let text = "BT /F 14 Tf 10 50 Td (Pay twice) Tj ET";
    let form = part(
        &format!(
            "/Subtype/Form/BBox[0 0 200 100]/Group<</S/Transparency>>/Resources<<{HELVETICA}>>"
        ),
        text.as_bytes(),
    );
    let black = |inner: &[u8]| {
        part(
            "/Subtype/Form/BBox[0 0 200 100]/Group<</S/Transparency/CS/DeviceGray>>",
            inner,
        )
    };
    let object = "/XObject<</X 5 0 R>>/ExtGState<</G<</ca 0>>>>";
    let masked = format!("{HELVETICA}/ExtGState<</G<</SMask<</S/Luminosity/G 5 0 R>>>>>>");
    let corner = "q 0 0 m 200 0 l 200 5 l 0 5 l 0 100 l -1 100 l h W n";
    for (content, resources, objects, expected) in [
        (
            "/G gs /X Do".to_owned(),
            object,
            vec![form.clone()],
            "see-through",
        ),
        ("/X Do".into(), object, vec![form], ""),
        (
            format!("/G gs {text}"),
            &masked,
            vec![black(b"")],
            "cut off",
        ),
        (
            format!("/G gs {text}"),
            &masked,
            vec![black(b"1 g 0 0 200 100 re f 0 g 0 0 200 100 re f")],
            "cut off",
        ),
        (
            format!("/G gs {text}"),
            &masked,
            vec![black(b"1 g 0 40 99 30 re f")],
            "",
        ),
        (format!("{corner} {text} Q"), HELVETICA, vec![], "cut off"),
        (
            format!("q 0 0 m 200 0 l 100 100 l h W n {text} Q"),
            HELVETICA,
            vec![],
            "",
        ),
    ] {
        let (_, warnings) = draw(
            &doc(1),
            page(&content, resources, &objects),
            PageFormat::Svg,
        )
        .unwrap();
        let found = warnings.iter().any(|w| w.contains(expected));
        assert!(
            if expected.is_empty() {
                warnings.is_empty()
            } else {
                found
            },
            "{content}: {warnings:?}"
        );
    }
}

#[test]
fn notes_and_hidden_layers_stay_behind() {
    let red = b"1 0 0 rg 0 0 200 100 re f";
    let note = "/Annots[<</Type/Annot/Subtype/Stamp/Rect[0 0 200 100]/AP<</N 5 0 R>>>>]";
    let look = part("/Subtype/Form/BBox[0 0 200 100]", red);
    let data = page_with(b"", "", note, &[look]);
    assert_eq!(at(&pixels(data).0, 100, 50), [255; 3]);

    let layered = |rule: &str, content: &str| {
        file(&[
            b"<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[5 0 R]/D<</OFF[5 0 R]>>>>>>".to_vec(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R\
              /Resources<</Properties<</L 6 0 R>>/XObject<</X 7 0 R>>>>>>"
                .to_vec(),
            part("", content.as_bytes()),
            b"<</Type/OCG/Name(Off)>>".to_vec(),
            format!("<</Type/OCMD/VE{rule}>>").into_bytes(),
            part("/Subtype/Form/BBox[0 0 200 100]/OC 6 0 R", red),
        ])
    };
    let marked = "/OC /L BDC 1 0 0 rg 0 0 200 100 re f EMC";
    for (rule, shown) in [
        ("[/Not 5 0 R]", true),
        ("[/Not[/Not 5 0 R]]", false),
        ("[/And 5 0 R[/Not 5 0 R]]", false),
        ("[/Or 5 0 R[/Not 5 0 R]]", true),
    ] {
        let color = if shown { [255, 0, 0] } else { [255; 3] };
        assert_eq!(
            at(&pixels(layered(rule, marked)).0, 100, 50),
            color,
            "{rule}"
        );
        let form = draw(&doc(1), layered(rule, "/X Do"), PageFormat::Svg);
        assert_eq!(form.is_ok(), shown, "{rule}");
    }
}

#[test]
fn lines_patterns_and_sizes_are_those_of_the_file() {
    // A line that is wide in one direction only, and begins beside the page.
    let (wide, _) = pixels(page(
        "q 100 0 0 .01 0 0 cm 10 w -1 0 m -1 20000 l S Q",
        "",
        &[],
    ));
    assert_eq!(at(&wide, 100, 50), [0; 3]);
    // Thin lines stay thin where the units are large.
    let (thin, _) = pixels(page(
        "q 1000 0 0 500 0 0 cm .001 w 0 .1 m .2 .1 l S Q",
        "",
        &[],
    ));
    assert!(at(&thin, 100, 48)[0] > 200, "{:?}", at(&thin, 100, 48));
    // So do dashes: half of it is empty.
    let dashes = "q 1000 0 0 900 0 0 cm .05 w [.02 .02] 0 d 0 .05 m .2 .05 l S Q";
    let (dashed, _) = pixels(page(dashes, "", &[]));
    assert_eq!(
        (at(&dashed, 10, 50), at(&dashed, 30, 50)),
        ([0; 3], [255; 3])
    );
    // Ten pieces of a pattern lie over each other.
    let tile = part(
        "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 100 100]/XStep 10/YStep 100/Resources<<>>",
        b"1 0 0 rg 90 0 5 100 re f",
    );
    let fill = "/Pattern cs /P scn 0 0 200 100 re f";
    let (tiled, _) = pixels(page(fill, "/Pattern<</P 5 0 R>>", &[tile]));
    assert_eq!(
        (at(&tiled, 92, 50), at(&tiled, 97, 50)),
        ([255, 0, 0], [255; 3])
    );
    // Words in a pattern.
    let words = part(
        &format!(
            "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 50 50]/XStep 50/YStep 50\
             /Resources<<{HELVETICA}>>"
        ),
        b"BT /F 10 Tf 5 5 Td (Word) Tj ET",
    );
    let data = page(fill, "/Pattern<</P 5 0 R>>", &[words]);
    assert!(pdf(&doc(1), data).starts_with(b"%PDF"));
    // Units of two points.
    let natural = json!({ "medu": 1, "page": { "width": 500, "height": 500, "margin": 0 },
        "content": [{ "type": "image", "src": "a.pdf", "alt": "A page" }] });
    let data = page_with(b"0 0 200 100 re f", "", "/UserUnit 2", &[]);
    let (svg, _) = draw(&natural, data, PageFormat::Svg).unwrap();
    let svg = String::from_utf8(svg).unwrap();
    assert!(svg.contains("400"), "{svg}");
}

/// A picture that is shown often is read once, and counts once.
#[test]
fn pictures_count_once() {
    let picture = part(
        "/Subtype/Image/Width 2000/Height 2000/ColorSpace/DeviceGray/BitsPerComponent 1\
         /Filter/FlateDecode",
        &packed(&vec![0; 250 * 2000]),
    );
    let content = "q 10 0 0 10 95 45 cm /I Do Q ".repeat(100);
    let (seen, warnings) = pixels(page(&content, "/XObject<</I 5 0 R>>", &[picture]));
    assert_eq!((at(&seen, 100, 50), warnings.len()), ([0; 3], 0));
}

/// Every step that unpacks something is measured, and what a part leaves to
/// the parts it uses counts there.
#[test]
fn the_ways_around_the_measures_are_closed() {
    let start = Instant::now();
    let bomb = packed(&packed(&vec![b' '; 200 << 20]));
    let chain = |first: &str, data: &[u8]| {
        let about = format!("/Filter[{first}/FlateDecode/FlateDecode]");
        refused(file(&[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 4 0 R>>".to_vec(),
            part(&about, data),
        ]))
    };
    let mut runs: Vec<u8> = bomb
        .chunks(128)
        .flat_map(|c| [&[c.len() as u8 - 1], c].concat())
        .collect();
    runs.push(128);
    for (first, data) in [("/Crypt", &bomb), ("/RunLengthDecode", &runs)] {
        let e = chain(first, data);
        assert!(e.contains("too large"), "{first}: {e}");
    }

    let form = "/Subtype/Form/BBox[0 0 200 100]/Resources<<>>";
    let letter = "/Font<</T<</Type/Font/Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[1 0 0 1 0 0]\
        /FirstChar 97/LastChar 97/Widths[1]/Encoding<</Differences[97/a]>>/CharProcs<</a 6 0 R>>\
        /Resources<<>>>>>>/XObject<</X 5 0 R>>";
    let helvetica = format!("{HELVETICA}/XObject<</X 5 0 R>>");
    let names = (0..21).map(|i| format!("/N{i}")).collect::<String>();
    let tint = format!("/ColorSpace<</C[/DeviceN[{names}]/DeviceGray 5 0 R]>>");
    let sampled = format!(
        "/FunctionType 0/Domain[{}]/Range[0 1]/Size[{}]/BitsPerSample 1",
        "0 1 ".repeat(21),
        "2 ".repeat(21)
    );
    let bits = "/FunctionType 0/Domain[0 1]/Range[0 1 0 1 0 1]/Size[40000000]/BitsPerSample 1";
    for (content, resources, objects, expected) in [
        // A font, a way to write and dashes that are set outside of a form.
        (
            "BT /T 1 Tf /X Do ET".to_owned(),
            letter,
            vec![
                part(form, format!("({}) Tj", "a".repeat(20_000)).as_bytes()),
                part("", format!("10 0 d0 {}", "q Q ".repeat(20_000)).as_bytes()),
            ],
            "too large",
        ),
        (
            "BT /F 5 Tf 7 Tr /X Do ET".into(),
            &helvetica,
            vec![part(form, format!("({}) Tj", "A".repeat(9000)).as_bytes())],
            "shape of letters",
        ),
        (
            format!("[{}] 0 d /X Do", "1 ".repeat(100_000)),
            &helvetica,
            vec![part(form, b"0 0 m 9 9 l S")],
            "too many dashes",
        ),
        // A colour of many inks looks at each corner of its table.
        (
            format!(
                "/C cs {}",
                format!("{}scn 1 1 5 5 re f ", ".5 ".repeat(21)).repeat(200)
            ),
            &tint,
            vec![part(&sampled, &vec![0; 1 << 18])],
            "",
        ),
        // One bit in the file is a number in memory.
        (
            "/C cs .5 scn 0 0 9 9 re f".into(),
            "/ColorSpace<</C[/Separation/X/DeviceRGB 5 0 R]>>",
            vec![part(bits, &vec![0; 15_000_000])],
            "too large",
        ),
        (
            "/S sh".into(),
            "/Shading<</S 5 0 R>>",
            vec![part(
                "/ShadingType 5/VerticesPerRow 1000/ColorSpace/DeviceGray/BitsPerCoordinate 1\
                 /BitsPerComponent 1/Decode[0 200 0 200 0 1]",
                &vec![0; 4_000_000],
            )],
            "too large",
        ),
        (
            format!("0 0 m {}B", "0 0 1 1 v ".repeat(1_500_000)),
            "",
            vec![],
            "outline with too many pieces",
        ),
    ] {
        let e = refused(page(&content, resources, &objects));
        assert!(
            e.contains(expected) && e.contains("cannot be shown"),
            "{expected}: {e}"
        );
    }
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

/// Words about PDF files are no reason to refuse one.
#[test]
fn words_about_files_are_only_words() {
    let lines = "(The word stream, and up the stream with /Encrypt) Tj 0 1 Td ".repeat(300);
    let content = format!("BT /F 1 Tf 9 9 Td {lines} ET");
    let data = page(&content, HELVETICA, &[]);
    assert!(draw(&doc(1), data.clone(), PageFormat::Svg).is_ok());
    // The word for protection may be written with escapes.
    let text = String::from_utf8(data).unwrap();
    let locked = text.replace("/Root 1 0 R", "/Root 1 0 R/#45ncrypt<</Filter/Standard>>");
    let e = refused(locked.into_bytes());
    assert!(e.contains("encrypted"), "{e}");
}

/// A tile may be far larger than the page before it is made small.
#[test]
fn large_tiles_that_are_made_small_are_whole() {
    let tile = part(
        "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 1000 1000]/XStep 1000/YStep 1000\
         /Matrix[.05 0 0 .05 0 0]/Resources<<>>",
        b"1 0 0 rg 100 100 300 300 re f 0 0 1 rg 600 600 300 300 re f",
    );
    let content = "/Pattern cs /P scn 0 0 200 100 re f";
    let (seen, warnings) = pixels(page(content, "/Pattern<</P 5 0 R>>", &[tile]));
    assert!(warnings.is_empty(), "{warnings:?}");
    for (x, y) in [(0, 0), (50, 0), (150, 50)] {
        assert_eq!(at(&seen, x + 10, 99 - y - 10), RED, "{x} {y}");
        assert_eq!(at(&seen, x + 35, 99 - y - 35), [0, 0, 255], "{x} {y}");
        assert_eq!(at(&seen, x + 35, 99 - y - 10), WHITE, "{x} {y}");
    }
}

#[test]
fn words_in_the_colour_of_what_is_behind_them_are_reported() {
    let text = "BT /F 12 Tf 20 50 Td (HIDDEN words) Tj ET";
    let white = format!("1 g {text}");
    let black = format!("0 g {text}");
    let turned = |m: &str| format!("0 g BT /F 12 Tf {m} Tm (HIDDEN words) Tj ET");
    let mode = |name: &str| format!("{HELVETICA}/ExtGState<</G<</BM/{name}>>>>");
    let sweep = |from: &str, to: &str| {
        format!(
            "/ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 200 0]/Extend[true true]\
             /Function<</FunctionType 2/Domain[0 1]/C0[{from}]/C1[{to}]/N 1>>"
        )
    };
    let pattern = |from: &str, to: &str| {
        format!(
            "{HELVETICA}/Pattern<</P<</PatternType 2/Shading<<{}>>>>>>",
            sweep(from, to)
        )
    };
    let masked = format!("{HELVETICA}/ExtGState<</G<</SMask<</S/Luminosity/G 5 0 R>>>>>>");
    let mask = |inner: &str, more: &str| {
        let about = "/Subtype/Form/BBox[0 0 200 100]/Group<</S/Transparency/CS/DeviceGray>>";
        vec![part(&format!("{about}{more}"), inner.as_bytes())]
    };
    let dark = format!(
        "/Resources<</Shading<</S<<{}>>>>>>",
        sweep("0 0 0", "0 0 0")
    );
    let light = format!(
        "/Resources<</Shading<</S<<{}>>>>>>",
        sweep("0 0 0", "1 1 1")
    );
    let tile =
        "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 9/YStep 9/Resources<<>>";
    let tiled = format!("{HELVETICA}/Pattern<</P 5 0 R>>");
    let plain = HELVETICA.to_owned();
    let painted = format!("/Pattern cs /P scn {text}");
    let halves = "1 g 0 0 200 100 re f 0 g 0 0 60 100 re f 60 0 140 100 re f";
    for (name, content, resources, objects, expected) in [
        (
            "painted where nobody looks",
            format!("q 0 0 1 1 re W n 1 0 0 rg 0 0 200 100 re f Q {white}"),
            plain.clone(),
            vec![],
            "colour of the paper",
        ),
        (
            "covered again",
            format!("1 0 0 rg 0 0 200 100 re f 1 g 0 0 200 100 re f {white}"),
            plain.clone(),
            vec![],
            "colour of the paper",
        ),
        (
            "painted",
            format!("1 0 0 rg 0 0 200 100 re f {white}"),
            plain.clone(),
            vec![],
            "",
        ),
        (
            "on a thick line",
            format!("0 0 1 RG 30 w 0 54 m 200 54 l S {white}"),
            plain.clone(),
            vec![],
            "",
        ),
        (
            "beside a thick line",
            format!("0 0 1 RG 9 w 0 0 m 200 0 l 200 100 l S {white}"),
            plain.clone(),
            vec![],
            "colour of the paper",
        ),
        (
            "lighten",
            format!("/G gs {black}"),
            mode("Lighten"),
            vec![],
            "see-through",
        ),
        (
            "screen",
            format!("/G gs {black}"),
            mode("Screen"),
            vec![],
            "see-through",
        ),
        (
            "multiply",
            format!("/G gs {black}"),
            mode("Multiply"),
            vec![],
            "",
        ),
        (
            "difference",
            format!("/G gs {white}"),
            mode("Difference"),
            vec![],
            "",
        ),
        (
            "white gradient",
            painted.clone(),
            pattern("1 1 1", "1 1 1"),
            vec![],
            "colour of the paper",
        ),
        (
            "gradient",
            painted.clone(),
            pattern("1 1 1", "1 0 0"),
            vec![],
            "",
        ),
        (
            "empty tile",
            painted.clone(),
            tiled.clone(),
            vec![part(tile, b"")],
            "see-through",
        ),
        (
            "tile",
            painted,
            tiled,
            vec![part(tile, b"1 0 0 rg 0 0 5 5 re f")],
            "",
        ),
        (
            "black mask",
            format!("/G gs {black}"),
            masked.clone(),
            mask("/S sh", &dark),
            "cut off",
        ),
        (
            "mask",
            format!("/G gs {black}"),
            masked.clone(),
            mask("/S sh", &light),
            "",
        ),
        (
            "mask of two halves",
            format!("/G gs {black}"),
            masked,
            mask(halves, ""),
            "cut off",
        ),
        (
            "narrow",
            turned(".001 0 0 100 20 0"),
            plain.clone(),
            vec![],
            "smaller than one point",
        ),
        (
            "flat",
            turned("100 0 0 .001 0 50"),
            plain.clone(),
            vec![],
            "smaller than one point",
        ),
        ("turned", turned("0 1 -1 0 50 5"), plain, vec![], ""),
    ] {
        let data = page(&content, &resources, &objects);
        let (_, warnings) = draw(&doc(1), data, PageFormat::Svg).unwrap();
        let right = if expected.is_empty() {
            warnings.is_empty()
        } else {
            warnings.iter().any(|w| w.contains(expected))
        };
        assert!(right, "{name}: {warnings:?}");
    }
}

/// A text has to differ from what is behind a fair part of it, not from
/// something that lies near.
#[test]
fn a_fair_part_of_a_text_has_to_be_seen() {
    let words = "BT /F 12 Tf 20 50 Td (HIDDEN words) Tj ET";
    let white = format!("1 g {words}");
    let red = format!("1 0 0 rg 0 0 200 100 re f {words}");
    let state = |inner: &str| format!("{HELVETICA}/ExtGState<</G<<{inner}>>>>");
    let plain = HELVETICA.to_owned();
    let form = |resources: &str, content: &str| {
        vec![part(
            &format!(
                "/Subtype/Form/BBox[0 0 200 100]/Group<</S/Transparency/CS/DeviceGray>>\
                 /Resources<<{HELVETICA}{resources}>>"
            ),
            content.as_bytes(),
        )]
    };
    let twice = "/ExtGState<</G<</ca .1>>>>/XObject<</X 5 0 R>>".to_owned();
    for (name, content, resources, objects, expected) in [
        (
            "on its colour",
            red,
            plain.clone(),
            vec![],
            "what is behind it",
        ),
        (
            "on a round box of its colour",
            format!("1 0 0 rg 0 40 m 0 90 0 90 50 90 c 190 90 l 190 20 l 0 20 l h f {words}"),
            plain.clone(),
            vec![],
            "what is behind it",
        ),
        (
            "on another",
            format!("1 0 0 rg 0 0 200 100 re f {white}"),
            plain.clone(),
            vec![],
            "",
        ),
        (
            "beside a speck",
            format!("0 g 30 52 .5 .5 re f {white}"),
            plain.clone(),
            vec![],
            "colour of the paper",
        ),
        (
            "on a thin line",
            format!("0 g 0 52 200 .3 re f {white}"),
            plain.clone(),
            vec![],
            "colour of the paper",
        ),
        (
            "on many thin lines",
            format!(
                "0 g {} {white}",
                (46..62)
                    .map(|y| format!("0 {y} 200 .5 re f "))
                    .collect::<String>()
            ),
            plain.clone(),
            vec![],
            "",
        ),
        (
            "half on a box",
            format!("0 g 0 0 60 100 re f {white}"),
            plain.clone(),
            vec![],
            "",
        ),
        (
            "on two halves",
            format!("0 0 1 rg 0 0 200 100 re f 1 g 0 0 60 100 re f 60 0 140 100 re f {white}"),
            plain.clone(),
            vec![],
            "colour of the paper",
        ),
        (
            "through a slit",
            format!("q 0 0 22 100 re W n 0 g {words} Q"),
            plain.clone(),
            vec![],
            "cut off",
        ),
        (
            "through a mask with a speck",
            format!("/G gs 0 g {words}"),
            state("/SMask<</S/Luminosity/G 5 0 R>>"),
            form("", "1 g 25 50 .1 .1 re f"),
            "cut off",
        ),
        (
            "faint within something faint",
            "/G gs /X Do".into(),
            twice,
            form("/ExtGState<</H<</ca .1>>>>", &format!("/H gs 0 g {words}")),
            "see-through",
        ),
        (
            "as faint as once",
            "/X Do".into(),
            "/XObject<</X 5 0 R>>".into(),
            form("/ExtGState<</H<</ca .1>>>>", &format!("/H gs 0 g {words}")),
            "",
        ),
        (
            "below a veil of white",
            format!("0 g 0 0 200 100 re f /G gs 1 g 0 0 200 100 re f {white}"),
            state("/ca .5"),
            vec![],
            "",
        ),
    ] {
        let (_, warnings) = draw(
            &doc(1),
            page(&content, &resources, &objects),
            PageFormat::Svg,
        )
        .unwrap();
        assert!(
            if expected.is_empty() {
                warnings.is_empty()
            } else {
                warnings.iter().any(|w| w.contains(expected))
            },
            "{name}: {warnings:?}"
        );
    }
}

/// What a mask lets through is worked out once, and not for ever.
#[test]
fn masks_and_gradients_that_are_used_often_take_their_time_once() {
    let start = std::time::Instant::now();
    let masked = |inner: &str, content: &str| {
        let resources = format!("{HELVETICA}/ExtGState<</G<</SMask<</S/Luminosity/G 5 0 R>>>>>>");
        let about = "/Subtype/Form/BBox[0 0 200 100]/Group<</S/Transparency/CS/DeviceGray>>";
        let file = page(content, &resources, &[part(about, inner.as_bytes())]);
        draw(&doc(1), file, PageFormat::Svg).unwrap().1
    };
    let use_it = "/G gs BT /F 12 Tf 20 50 Td (words) Tj ET ";
    let holes: String = (0..4_000)
        .map(|i| {
            format!(
                "1 g {} 1 1 1 re f 0 g {} 1 1 1 re f ",
                i % 200,
                (i + 1) % 200
            )
        })
        .collect();
    let warnings = masked(&holes, use_it);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    masked(&holes, &use_it.repeat(100));
    // A colour that is computed, for a place that is always the same.
    let sweep =
        "/Shading<</S<</ShadingType 1/ColorSpace/DeviceRGB/Domain[0 200 0 100]/Function 5 0 R>>>>";
    let program = part(
        "/FunctionType 4/Domain[0 200 0 100]/Range[0 1 0 1 0 1]",
        format!(
            "{{ 100 div exch 200 div exch {} 0 }}",
            "sin cos ".repeat(1000)
        )
        .as_bytes(),
    );
    let file = page(&"/S sh ".repeat(5000), sweep, &[program]);
    draw(&doc(1), file, PageFormat::Svg).unwrap();
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// A photo of 8 x 8 pixels of the colour 200, 120, 60.
fn flat_jpeg() -> Vec<u8> {
    let mut out = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    out.extend([8; 64]);
    // Brightness and two colours, each by itself.
    out.extend([0xff, 0xc0, 0, 17, 8, 0, 8, 0, 8, 3]);
    out.extend([1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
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

/// The colours of a photo are those the PDF says, not those the photo says.
#[test]
fn photos_keep_the_colours_the_pdf_says() {
    let photo = flat_jpeg();
    let mut p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    p3[9] = 0x40;
    let srgb = moxcms::ColorProfile::new_srgb().encode().unwrap();
    let mut own = photo.clone();
    let mut segment = vec![0xff, 0xe2];
    segment.extend((16 + p3.len() as u16).to_be_bytes());
    segment.extend(b"ICC_PROFILE\0\x01\x01");
    segment.extend(&p3);
    own.splice(2..2, segment);
    let image = |photo: &[u8], space: &str| {
        let about = format!(
            "/Subtype/Image/Width 8/Height 8/BitsPerComponent 8/Filter/DCTDecode/ColorSpace{space}"
        );
        part(&about, photo)
    };
    let shown = |photo: &[u8], space: &str, profile: &[u8]| {
        let objects = [image(photo, space), part("/N 3", profile)];
        let file = page("200 0 0 100 0 0 cm /X Do", "/XObject<</X 5 0 R>>", &objects);
        let colour = at(&pixels(file.clone()).0, 100, 50);
        let pdf = pdf(&doc(1), file);
        let is_named = pdf.windows(9).any(|w| w == b"/ICCBased");
        (colour, is_named)
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
    let (plain, wide) = ([200, 120, 60], [213, 115, 41]);
    for (name, photo, space, profile, colour, is_named) in [
        ("none", &photo, "/DeviceRGB", &p3, plain, false),
        ("wide", &photo, "[/ICCBased 6 0 R]", &p3, wide, true),
        ("sRGB", &photo, "[/ICCBased 6 0 R]", &srgb, plain, false),
        ("of its own", &own, "/DeviceRGB", &srgb, plain, false),
        ("both", &own, "[/ICCBased 6 0 R]", &srgb, plain, false),
    ] {
        let (found, named) = shown(photo, space, profile);
        assert!(near(found, colour), "{name}: {found:?}");
        assert_eq!(named, is_named, "{name}");
    }
}

/// A scanned picture may be small and still paint over itself very often.
#[test]
fn scanned_pictures_that_paint_too_much_are_left_out() {
    let segment = |number: u32, kind: u8, data: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend([kind, 0, 1]);
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
        out
    };
    let scan = |times: u32| {
        let mut size = [3000_u32.to_be_bytes(); 2].concat();
        let mut data = segment(0, 48, &[&size[..], &[0; 11]].concat());
        size.extend([0; 9]);
        // Packed as faxes are: nothing but the end.
        size.extend([1, 0x00, 0x10, 0x01]);
        for i in 0..times {
            data.extend(segment(i + 1, 38, &size));
        }
        data
    };
    let about = |more: &str| {
        format!(
            "/Subtype/Image/Width 3000/Height 3000/ColorSpace/DeviceGray/BitsPerComponent 1\
             /Filter/JBIG2Decode{more}"
        )
    };
    let shown = |objects: &[Vec<u8>]| {
        let start = Instant::now();
        let (_, warnings) = pixels(page(
            "q 100 0 0 100 0 0 cm /I Do Q",
            "/XObject<</I 5 0 R>>",
            objects,
        ));
        assert!(start.elapsed().as_secs() < 20);
        warnings
    };
    assert_eq!(shown(&[part(&about(""), &scan(3))]), Vec::<String>::new());
    let many = shown(&[part(&about(""), &scan(20_000))]);
    assert!(many[0].contains("too many pixels"), "{many:?}");
    // What it shares with others is packed in the same way and shares itself.
    let own = about("/DecodeParms<</JBIG2Globals 6 0 R>>");
    let shared = part(
        "/Filter/JBIG2Decode/DecodeParms<</JBIG2Globals 6 0 R>>",
        &scan(1),
    );
    let itself = shown(&[part(&own, &scan(1)), shared]);
    assert!(itself[0].contains("is left out"), "{itself:?}");
    // The same part named very often is read once, and many parts not at all.
    let zeros = part("/Filter/FlateDecode", &packed(&vec![0; 30 << 20]));
    let named = |n: usize, many: bool| {
        let one = |i: usize| format!("<</JBIG2Globals {} 0 R>>", if many { 6 + i } else { 6 });
        let all: String = (0..n).map(one).collect();
        about(&format!("/DecodeParms[{all}]"))
    };
    let often = shown(&[part(&named(5000, false), &scan(1)), zeros.clone()]);
    assert_eq!(often, Vec::<String>::new());
    let mut objects = vec![part(&named(3, true), &scan(1))];
    objects.extend([zeros.clone(), zeros.clone(), zeros]);
    let many = shown(&objects);
    assert!(many[0].contains("is left out"), "{many:?}");
}

/// A picture in JPEG 2000 may bring its own colours.
#[test]
fn colours_follow_the_profile_within_jpeg_2000() {
    let boxed = |kind: &[u8], data: &[u8]| {
        let mut out = (data.len() as u32 + 8).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(data);
        out
    };
    let grey = moxcms::ColorProfile::new_gray_with_gamma(3.0)
        .encode()
        .unwrap();
    // 10 times 10 pixels without any data, which are all of the middle.
    let mut stream = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0];
    for n in [10_u32, 10, 0, 0, 10, 10, 0, 0] {
        stream.extend(n.to_be_bytes());
    }
    stream.extend([0, 1, 7, 1, 1]);
    stream.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]);
    stream.extend([0xff, 0x5c, 0, 4, 0x40, 8 << 3]);
    stream.extend([
        0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 15, 0, 1, 0xff, 0x93, 0, 0xff, 0xd9,
    ]);
    let mut made = boxed(b"jP  ", &[0x0d, 0x0a, 0x87, 0x0a]);
    made.extend(boxed(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    let head = boxed(b"ihdr", &[0, 0, 0, 10, 0, 0, 0, 10, 0, 1, 7, 7, 0, 0]);
    let color = boxed(b"colr", &[&[2, 0, 0], &grey[..]].concat());
    made.extend(boxed(b"jp2h", &[head, color].concat()));
    made.extend(boxed(b"jp2c", &stream));
    let shown = |space: &str| {
        let about = format!("/Subtype/Image/Width 10/Height 10/Filter/JPXDecode{space}");
        let (seen, warnings) = pixels(page(
            "q 100 0 0 100 0 0 cm /I Do Q",
            "/XObject<</I 5 0 R>>",
            &[part(&about, &made)],
        ));
        assert_eq!(warnings, Vec::<String>::new());
        at(&seen, 50, 50)[0]
    };
    let light = (128.0_f64 / 255.0).powi(3);
    let v = ((1.055 * light.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8;
    assert!(shown("").abs_diff(v) < 3, "{} {v}", shown(""));
    // What the PDF says goes before.
    assert!(shown("/ColorSpace/DeviceGray").abs_diff(128) < 3);
}

/// Numbers that programs do not read are not taken over.
#[test]
fn a_pattern_with_a_huge_step_gets_a_smaller_one() {
    let pattern = part(
        "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 20 20]/XStep 4294967295/YStep 20/Resources<<>>",
        b"1 0 0 rg 0 0 10 10 re f",
    );
    let file = page(
        "/Pattern cs /P scn 0 0 100 100 re f",
        "/Pattern<</P 5 0 R>>",
        &[pattern],
    );
    let made = pdf(&doc(1), file);
    let has = |what: &[u8]| made.windows(what.len()).any(|w| w == what);
    assert!(has(b"/XStep 1000000000"));
}

/// A page with fields, each given by what stands in its object and by what its
/// look draws.
fn form(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut objects = Vec::new();
    let mut names = String::new();
    for (i, (about, look)) in fields.iter().enumerate() {
        let (at, number) = (10 + 30 * i, 5 + 2 * i);
        names.push_str(&format!("{number} 0 R "));
        let ap = if look.is_empty() {
            String::new()
        } else {
            format!("/AP<</N {} 0 R>>", number + 1)
        };
        objects.push(
            format!(
                "<</Type/Annot/Subtype/Widget/Rect[10 {at} 110 {}]{ap}{about}>>",
                at + 20
            )
            .into_bytes(),
        );
        objects.push(part(
            &format!("/Subtype/Form/BBox[0 0 50 10]/Resources<<{HELVETICA}>>"),
            look.as_bytes(),
        ));
    }
    page_with(b"", "", &format!("/Annots[{names}]"), &objects)
}

fn with_fields(data: Vec<u8>) -> (String, Vec<String>) {
    let mut doc = doc(1);
    doc["content"][0]["fields"] = json!(true);
    let (svg, warnings) = draw(&doc, data, PageFormat::Svg).unwrap();
    (String::from_utf8(svg).unwrap(), warnings)
}

#[test]
fn filled_fields_are_shown_if_asked_for() {
    let look = "1 0 0 rg 0 0 50 10 re f BT /F 8 Tf 0 g 2 2 Td (Er) Tj 12 0 Td (ika) Tj ET";
    let data = form(&[("/FT/Tx/T(name)/V(Erika )", look), ("/FT/Tx/T(more)", "")]);
    // Left out unless asked for, which is said.
    let (found, warnings) = pixels(data.clone());
    assert_eq!(at(&found, 60, 80), [255; 3]);
    assert!(warnings[0].contains("has 1 fields of a form that are filled in"));
    let mut doc = doc(1);
    doc["content"][0]["fields"] = json!(true);
    let (png, warnings) = draw(&doc, data.clone(), PageFormat::Png { ppi: 72.0 }).unwrap();
    assert_eq!(warnings, [""; 0]);
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let each = reader.next_frame(&mut buf).unwrap().color_type.samples();
    let pixel = |x: usize, y: usize| buf[(y * 200 + x) * each..][..3].to_vec();
    // It is stretched into its place.
    assert_eq!(pixel(108, 88), [255, 0, 0]);
    assert_eq!(pixel(112, 88), [255; 3]);
    assert_eq!(pixel(108, 68), [255; 3]);
    // Its words stay words.
    let text = pdf(&doc, data);
    assert!(text.windows(10).any(|w| w == b"/ToUnicode"));
}

#[test]
fn fields_that_look_other_than_they_are_worth_are_reported() {
    let says = |about: &str, look: &str| with_fields(form(&[(about, look)])).1.join("; ");
    let text = |t: &str| format!("BT /F 8 Tf ({t}) Tj ET");
    let found = says("/FT/Tx/T(sum)/V(100)", &text("900"));
    assert!(
        found.contains("shows \"900\" in the field \"sum\", while its value is \"100\""),
        "{found}"
    );
    // In two bytes, in pieces and in other kinds of text.
    assert_eq!(says("/FT/Tx/T(a)/V<FEFF00410042>", &text("A B")), "");
    assert_eq!(says("/FT/Tx/T(a)/V<EFBBBF4142>", &text("AB")), "");
    assert_eq!(says("/FT/Tx/T(a)/V<80>", &text("\\225")), "");
    // With a value and no look, or the other way round.
    let found = says("/FT/Tx/T(a)/V(Yes)", "");
    assert!(found.contains("does not say how it looks; its value is \"Yes\""));
    assert!(says("/FT/Tx/T(a)", &text("Yes")).contains("while its value is \"\""));
    assert_eq!(says("/FT/Tx/T(a)", ""), "");
    // A secret is not told.
    assert_eq!(says("/FT/Tx/Ff 8192/T(a)/V(secret)", &text("***")), "");
    // Lists, whose entries may have two names.
    let two = "/FT/Ch/T(c)/Opt[[(de)(Germany)][(fr)(France)]]";
    assert_eq!(
        says(&format!("{two}/Ff 131072/V(de)"), &text("Germany")),
        ""
    );
    assert!(says(&format!("{two}/Ff 131072/V(de)"), &text("France")).contains("\"Germany\""));
    // Where none is marked, nobody can see which one it is.
    let found = says(&format!("{two}/V[(de)]"), &text("Germany France"));
    assert!(found.contains("does not mark in the list \"c\" that \"Germany\""));
    assert_eq!(says(&format!("{two}/V[(de)]"), &text("Germany")), "");
    assert!(says(&format!("{two}/V[(de)]"), &text("France")).contains("does not show \"Germany\""));
    // Letters nobody sees do not count, and what hides is not shown.
    let unseen = "BT /F 8 Tf 3 Tr (100) Tj ET";
    assert!(says("/FT/Tx/T(a)/V(100)", unseen).contains("shows no letters"));
    // What the file hides is told at the end.
    assert!(says("/FT/Tx/T(a)/F 2/V(100)", &text("900")).contains("that the file hides"));
    assert_eq!(says("/FT/Tx/T(a)/F 2", &text("900")), "");
}

/// Each way to show something else than the value that can be found.
#[test]
fn looks_that_hide_the_value_are_reported() {
    let says = |fields: &[(&str, &str)]| with_fields(form(fields)).1.join("; ");
    let text = |t: &str| format!("0 g BT /F 8 Tf 2 2 Td ({t}) Tj ET");
    let sum = "/FT/Tx/T(sum)/V(100)";
    let one = |look: String| says(&[(sum, &look)]);
    let hundred = text("100");
    // Beside the field, behind something, and cut off.
    assert!(one(hundred.replace("2 2 Td", "2 50 Td")).contains("no letters"));
    assert!(one(format!("{hundred} 1 g 0 0 50 10 re f")).contains("no letters"));
    assert!(one(format!("q 40 0 5 5 re W n {hundred} Q")).contains("no letters"));
    // Part of it.
    let end = format!("{} 1 g 15.2 0 30 10 re f", text("1000"));
    assert_eq!(one(end), "");
    // Another number drawn with lines, over nothing or beside the letters.
    let lines = "0 G 20 2 m 20 8 l 25 8 l 25 5 l 20 5 l S";
    assert!(one(format!("{hundred} {lines}")).contains("something else than letters"));
    assert!(says(&[("/FT/Tx/T(sum)", lines)]).contains("something else than letters"));
    // Frames, grounds and the lines between the places of letters are usual.
    for usual in [
        "0.9 g 0 0 50 10 re f 0 G 0.5 0.5 49 9 re S",
        "0 G 10 0 m 10 10 l 20 0 m 20 10 l S",
        "0.5 g 1 1 m 1 9 l 49 9 l 48 8 l 2 8 l 2 2 l f",
        "0 G 1 0.5 m 49 0.5 l S",
        "1 g 1 1 48 8 re f",
    ] {
        assert_eq!(one(format!("{usual} {hundred}")), "", "{usual}");
        assert_eq!(says(&[("/FT/Tx/T(sum)", usual)]), "", "{usual}");
    }
    // Nine as large as the field, and a line so wide that it hides all.
    let nine =
        "0 g 0 0 .1 .1 re 49.9 9.9 .1 .1 re 20 2 5 1 re 24 2 1 6 re 20 7 5 1 re 20 4 1 4 re f";
    assert!(one(format!("{hundred} {nine}")).contains("something else than letters"));
    assert!(one(format!("{hundred} 1 G 20 w 0 5 m 50 5 l S")).contains("no letters"));
    // Two areas that leave a narrow line of it.
    assert!(one(format!("{hundred} 1 g 0 0 50 4.6 re 0 4.8 50 6 re f")).contains("no letters"));
    // A field that comes later lies over it.
    let over = form(&[(sum, &hundred), ("/FT/Sig/T(s)", "1 g 0 0 50 10 re f")]);
    let over = String::from_utf8_lossy(&over).replace("[10 40 110 60]", "[10 10 110 30]");
    let found = with_fields(over.into_bytes()).1.join("; ");
    assert!(found.contains("no letters in the field \"sum\""), "{found}");
    // Which entry of a list is marked.
    let list = |value: &str| {
        let about = format!("/FT/Ch/T(l)/Opt[(A)(B)]{value}");
        let look = format!(
            "0.6 0.7 1 rg 25 0 20 10 re f {} BT /F 8 Tf 30 2 Td (B) Tj ET",
            text("A")
        );
        says(&[(&about, &look)])
    };
    assert_eq!(list("/V(B)"), "");
    assert!(list("/V(A)").contains("marks \"B\" in the list \"l\", while its value is \"A\""));
    assert!(list("").contains("marks \"B\""));
    let marked = |look: &str, value: &str, at: &str| {
        let about = format!("/FT/Ch/T(l)/Opt[(1)(10)(1000)]{value}");
        let text = format!("0 g BT /F 8 Tf 2 2 Td (10) Tj ET BT /F 8 Tf {at} Td (1000) Tj ET");
        says(&[(&about, &format!("{look} {text}"))])
    };
    for look in [
        "0.6 g 25 0 25 10 re f",
        "0.6 g 27 0 m 50 0 l 50 10 l 25 10 l 25 2 l 25 1 26 0 27 0 c f",
        "0 G 25 1 24 8 re S",
    ] {
        assert!(
            marked(look, "/V(10)", "30 2").contains("marks \"1000\""),
            "{look}"
        );
        assert_eq!(marked(look, "/V(1000)", "30 2"), "", "{look}");
    }
    assert!(marked("0.6 g 2 0 44 10 re f", "/V(10)", "30 2").contains("marks \"101000\""));
    // Numbers that a script writes in another way, and letters that stand from
    // right to left or have accents of their own.
    let number = "/FT/Tx/T(n)/V(1234.5)";
    let script = "/AA<</F<</S/JavaScript/JS(x)>>>>";
    let shown = |t: &str| says(&[(&format!("{number}{script}"), &text(t))]);
    for good in ["1.234,50", "1,234.50", "1 234,5", "EUR 1234.5", "1235"] {
        assert_eq!(shown(good), "", "{good}");
    }
    for bad in [
        "1.334,50",
        "-1.234,50",
        "12,345",
        "1234.5 not paid",
        "1236",
        "",
    ] {
        assert!(shown(bad).contains("value is \"1234.5\""), "{bad}");
    }
    assert!(says(&[(number, &text("1.234,50"))]).contains("1.234,50"));
    assert_eq!(says(&[("/FT/Tx/T(n)/V<FEFF00750308>", &text("\\374"))]), "");
    // The arrow of a list that opens.
    let arrow = format!("{} 0 g 44 6 m 48 6 l 46 4 l h f", text("A"));
    assert_eq!(
        says(&[("/FT/Ch/Ff 131072/Opt[(A)(B)]/T(n)/V(A)", &arrow)]),
        ""
    );
    assert!(says(&[("/FT/Tx/T(n)/V(A)", &arrow)]).contains("something else"));
    // A password that can be read.
    let secret = "/FT/Tx/Ff 8192/T(a)/V(x)";
    assert!(says(&[(secret, &text("PAID"))]).contains("for a password"));
    // A value that is too long to compare, and one that many fields name.
    let long = format!("/FT/Tx/T(a)/V({})", "a".repeat(100_001));
    assert!(says(&[(&long, &text("a"))]).contains("not compared"));
}

/// Letters that are all there, and still say something else.
#[test]
fn letters_that_look_like_others_are_reported() {
    let says = |about: &str, look: &str| with_fields(form(&[(about, look)])).1.join("; ");
    let text = |t: &str| format!("0 g BT /F 8 Tf 2 2 Td ({t}) Tj ET");
    let at = |t: &str, x: f64| format!("0 g BT /F 8 Tf {x} 2 Td ({t}) Tj ET ");
    let one = |value: &str, look: &str| says(&format!("/FT/Tx/T(a)/V({value})"), look);
    // In another order, over each other, upside down, mirrored, blurred.
    let turned = at("1", 12.0) + &at("9", 2.0);
    assert!(one("19", &turned).contains("shows \"91\""));
    assert_eq!(one("91", &turned), "");
    let over = at("1", 2.0) + &at("0", 8.0).repeat(3);
    for look in [
        over.as_str(),
        "0 g BT /F 8 Tf -1 0 0 -1 20 8 Tm (6) Tj ET",
        "0 g BT /F 8 Tf -1 0 0 1 20 2 Tm (6) Tj ET",
        "0 g 14 w BT 1 Tr /F 8 Tf 2 2 Td (6) Tj ET",
    ] {
        let value = if look == over { "1000" } else { "6" };
        assert!(one(value, look).contains("look like others"), "{look}");
    }
    // Covered or cut off in part, also by many areas that hide a little each.
    let eight = format!("{} 1 g 2 2 1.4 6 re f", text("8"));
    assert!(one("8", &eight).contains("covered in part"));
    let cut = format!(
        "{} q 20 0 9 2.5 re W n BT /F 14 Tf 20 -2 Td (8) Tj ET Q",
        text("8")
    );
    assert!(one("8", &cut).contains("cut off in part"));
    // Small pieces, the sign of a list that opens, and the place for a hyphen.
    let point = format!("{} 0 g 12 2 1 1 re f", text("10 00"));
    assert!(one("1000", &point).contains("something else than letters"));
    let list = "/FT/Ch/Ff 131072/Opt[(1)(2)]/T(a)/V(1)";
    let ring = format!("{} 0 g 40 2 6 6 re 41 3 4 4 re f*", text("1"));
    assert!(says(list, &ring).contains("something else"));
    assert!(one("100", &text("\\255100")).contains("shows \"-100\""));
    // Digits are never put into other groups.
    let number = |value: &str, shown: &str| {
        let about = format!("/FT/Tx/T(a)/V({value})/AA<</F<</S/JavaScript/JS(x)>>>>");
        says(&about, &text(shown).replace("F 8 Tf", "F 5 Tf"))
    };
    for (value, shown) in [
        ("1000", "10,00"),
        ("100000", "1000,00"),
        ("1234567", "1.2.3.4.5.67"),
        ("5551234567", "555-123-4568"),
        ("100", "-100"),
    ] {
        assert!(!number(value, shown).is_empty(), "{shown}");
    }
    for (value, shown) in [
        ("1234567", "1,234,567.00"),
        ("1234567", "12,34,567"),
        ("5551234567", "\\(555\\) 123-4567"),
        ("123456789", "123-45-6789"),
    ] {
        assert_eq!(number(value, shown), "", "{shown}");
    }
    // A light mark is one too, and the frame of a list is none.
    let list = |look: &str| says("/FT/Ch/T(l)/Opt[(A)(B)]/V(A)", look);
    let (a, b) = (text("A"), at("B", 30.0));
    assert!(list(&format!("1 1 .4 rg 25 0 20 10 re f {a} {b}")).contains("marks \"B\""));
    let bevel = "0.5 g 49 9 m 49 1 l 1 1 l 2 2 l 48 2 l 48 8 l f 0 G 1 1 48 8 re s";
    let look = format!("{bevel} 1 1 .4 rg 0 0 20 10 re f {a} {b}");
    assert_eq!(list(&look), "");
}

#[test]
fn what_fields_hold_is_read_with_limits() {
    let mut doc = doc(1);
    let start = std::time::Instant::now();
    let options: String = (0..10_000).map(|i| format!("[(k{i})(v)]")).collect();
    let values = "(zz)".repeat(1000);
    for (about, part_) in [
        (
            "/FT/Tx/T 5 0 R/V 5 0 R",
            part("/Filter/FlateDecode", &packed(&vec![b' '; 30 << 20])),
        ),
        (
            "/FT/Ch/T(a)/Opt 5 0 R/V 6 0 R",
            format!("[{options}]").into_bytes(),
        ),
        (
            "/FT/Btn/T(a)/V/x/AP<</N 5 0 R>>",
            format!(
                "<<{}>>",
                (0..20_000)
                    .map(|i| format!("/k{i} 1 0 R"))
                    .collect::<String>()
            )
            .into_bytes(),
        ),
        (
            "/FT/Tx/T(a)/V 5 0 R",
            format!("({})", "a".repeat(3 << 20)).into_bytes(),
        ),
    ] {
        let widget = format!("<</Subtype/Widget/Rect[0 0 9 9]{about}>>");
        let data = page_with(
            b"",
            "",
            &format!("/Annots[{}]", "7 0 R ".repeat(3000)),
            &[
                part_,
                format!("[{values}]").into_bytes(),
                widget.into_bytes(),
            ],
        );
        for fields in [false, true] {
            doc["content"][0]["fields"] = json!(fields);
            assert!(
                !draw(&doc, data.clone(), PageFormat::Svg)
                    .unwrap()
                    .1
                    .is_empty()
            );
        }
    }
    // Many letters under an outline with many pieces.
    doc["content"][0]["fields"] = json!(true);
    let letters = format!("BT /F 8 Tf 2 2 Td ({}) Tj ET", "1".repeat(40_000));
    let outline = format!("0 0 m {} f", "50 10 l 0 0 l ".repeat(20_000));
    let data = form(&[("/FT/Tx/T(a)/V(1)", &format!("0 Tc {letters} {outline}"))]);
    let _ = draw(&doc, data, PageFormat::Svg);
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

#[test]
fn boxes_that_look_other_than_they_are_worth_are_reported() {
    let boxed = |value: &str, state: &str| {
        let widget = format!(
            "<</Type/Annot/Subtype/Widget/Rect[10 10 30 30]/Parent 8 0 R{state}\
             /AP<</N<</Yes 6 0 R/Off 7 0 R>>>>>>"
        );
        let more = "/Annots[5 0 R]";
        let objects = [
            widget.into_bytes(),
            part("/Subtype/Form/BBox[0 0 10 10]", b"0 0 10 10 re f"),
            part("/Subtype/Form/BBox[0 0 10 10]", b""),
            format!("<</FT/Btn/T(agree){value}/Kids[5 0 R]>>").into_bytes(),
        ];
        with_fields(page_with(b"", "", more, &objects)).1.join("; ")
    };
    assert_eq!(boxed("/V/Yes", "/AS/Yes"), "");
    assert_eq!(boxed("/V/Off", "/AS/Off"), "");
    assert_eq!(boxed("", ""), "");
    // Another button of the same group.
    assert_eq!(boxed("/V/Other", "/AS/Off"), "");
    assert!(boxed("/V/Yes", "/AS/Off").contains("\"agree\" without a tick"));
    assert!(boxed("/V/Off", "/AS/Yes").contains("\"agree\" with a tick"));
    // Buttons that do something have no value.
    assert_eq!(boxed("/Ff 65536", "/AS/Yes"), "");
}

/// The value and the name of the look agree, but not what it draws.
#[test]
fn boxes_whose_looks_are_wrong_are_reported() {
    let boxed = |state: &str, on: &str, off: &str| {
        let widget = format!(
            "<</Type/Annot/Subtype/Widget/Rect[10 10 30 30]/FT/Btn/T(agree)/V/{state}/AS/{state}\
             /AP<</N<</Yes 6 0 R/Off 7 0 R>>>>>>"
        );
        let about = format!("/Subtype/Form/BBox[0 0 10 10]/Resources<<{HELVETICA}>>");
        let looks = [on, off].map(|l| part(&about, l.as_bytes()));
        let [on, off] = looks;
        let objects = [widget.into_bytes(), on, off];
        with_fields(page_with(b"", "", "/Annots[5 0 R]", &objects))
            .1
            .join("; ")
    };
    let frame = "0.5 0.5 9 9 re S";
    let circle = "9 5 m 9 7.2 7.2 9 5 9 c 2.8 9 1 7.2 1 5 c 1 2.8 2.8 1 5 1 c 7.2 1 9 2.8 9 5 c s";
    let dot = "0 g 3 3 4 4 re f";
    let tick = "2 5 m 4 3 l 8 8 l S";
    let cross = "0 0 m 10 10 l 0 10 m 10 0 l S";
    let letter = "0 g BT /F 8 Tf 2 2 Td (4) Tj ET";
    let arcs =
        "9 5 m 9 7.2 7.2 9 5 9 c 2.8 9 1 7.2 1 5 c S 1 5 m 1 2.8 2.8 1 5 1 c 7.2 1 9 2.8 9 5 c S";
    let bevel = "0.9 g 0 0 10 10 re f 1 g 1 1 m 1 9 l 9 9 l 8 8 l 2 8 l 2 2 l f\
                 0.5 g 9 9 m 9 1 l 1 1 l 2 2 l 8 2 l 8 8 l f 0 G .5 .5 9 9 re s";
    let sides = "0 g 0 0 10 1 re f 0 9 10 1 re f 0 0 1 10 re f 9 0 1 10 re f";
    let ground = "1 g 0 0 10 10 re f 0 G 0 0 10 10 re S";
    for plain in [frame, circle, "", ground, arcs, bevel, sides] {
        for mark in [dot, tick, cross, letter] {
            let on = format!("{plain} {mark}");
            assert_eq!(boxed("Yes", &on, plain), "", "{on}");
            assert_eq!(boxed("Off", &on, plain), "", "{on}");
            assert!(boxed("Off", plain, &on).contains("may be a tick"), "{on}");
        }
        if !plain.is_empty() {
            assert!(boxed("Yes", plain, plain).contains("looks the same"));
            let spaced = format!("{plain} ");
            assert!(
                boxed("Yes", &spaced, plain).contains("nothing in the box"),
                "{plain}"
            );
        }
    }
    assert!(boxed("Yes", "", tick).contains("shows nothing in the box"));
    // A small box at the side, and something that moves the middle.
    let aside = "0 G .5 .5 4 4 re S 1 2.5 m 2 1 l 4 4 l S";
    for more in ["1 g 9.5 0 .5 10 re f", "0 g 9.8 0 .2 .2 re f"] {
        let look = format!("{aside} {more}");
        assert!(boxed("Off", "", &look).contains("may be a tick"), "{more}");
    }
    assert_eq!(boxed("Off", "", "0 G .5 .5 4 4 re S"), "");
}

#[test]
fn fields_cannot_do_harm() {
    let doc = {
        let mut doc = doc(1);
        doc["content"][0]["fields"] = json!(true);
        doc
    };
    // A look that draws itself, one that is far too large, circles of parents.
    let own = page_with(
        b"",
        "/XObject<</X 6 0 R>>",
        "/Annots[5 0 R]",
        &[
            b"<</Subtype/Widget/FT/Tx/Parent 5 0 R/Rect[0 0 9 9]/AP<</N 6 0 R>>>>".to_vec(),
            part("/Subtype/Form/BBox[0 0 9 9]", b"/X Do"),
        ],
    );
    assert!(
        draw(&doc, own, PageFormat::Svg)
            .unwrap_err()
            .contains("draws itself")
    );
    let bomb = packed(&vec![b' '; 40 << 20]);
    let large = page_with(
        b"",
        "",
        "/Annots[5 0 R]",
        &[
            b"<</Subtype/Widget/FT/Tx/Rect[0 0 9 9]/AP<</N 6 0 R>>>>".to_vec(),
            part("/Subtype/Form/BBox[0 0 9 9]/Filter/FlateDecode", &bomb),
        ],
    );
    assert!(
        draw(&doc, large, PageFormat::Svg)
            .unwrap_err()
            .contains("too large")
    );
    // Many that differ are not all named, and none breaks anything.
    let names: Vec<_> = (0..50).map(|i| format!("/FT/Tx/T(a{i})/V(1)")).collect();
    let many: Vec<_> = names.iter().map(|n| (n.as_str(), "q q q")).collect();
    let warnings = with_fields(form(&many)).1;
    assert_eq!(warnings.len(), 11);
    assert!(warnings[10].contains("40 more"));
    let good = form(&[(
        "/FT/Tx/T(name)/V(Erika)",
        "0 0 5 5 re f BT /F 8 Tf (E) Tj ET",
    )]);
    let from = good.windows(6).position(|w| w == b"/Annot").unwrap();
    for i in from..good.len() {
        for by in *b"0/< " {
            let mut bad = good.clone();
            bad[i] = by;
            let _ = draw(&doc, bad, PageFormat::Svg);
        }
    }
}

#[test]
fn several_pages_follow_each_other() {
    let mut all = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3>>".to_vec(),
    ];
    for i in 0..3 {
        let page = format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents {} 0 R>>",
            6 + i
        );
        all.push(page.into_bytes());
    }
    for color in ["1 0 0", "0 1 0", "0 0 1"] {
        all.push(part("", format!("{color} rg 0 0 200 100 re f").as_bytes()));
    }
    let data = file(&all);
    let pages = |pages: &str| {
        let mut doc = doc(1);
        doc["content"][0] =
            json!({ "type": "image", "src": "a.pdf", "pages": pages, "alt": "Page" });
        let mut files = Files::new();
        files.insert("a.pdf", data.clone());
        let mut seen = Vec::new();
        let (fonts, limits) = (FontBook::new(), Limits::default());
        let input = Input {
            json: &doc.to_string(),
            data: None,
            fonts: &fonts,
            files: &files,
            limits: &limits,
        };
        let options = PageOptions {
            format: PageFormat::Svg,
            ..PageOptions::default()
        };
        medu::render_pages(&input, &options, &mut |_, _, file| {
            let svg = String::from_utf8(file).unwrap();
            let has = |c: &str| svg.contains(c);
            seen.push(
                [has("#ff0000"), has("#00ff00"), has("#0000ff")]
                    .iter()
                    .position(|h| *h),
            );
            Ok(())
        })
        .map(|_| seen)
        .map_err(|e| e.to_string())
    };
    assert_eq!(pages("all").unwrap(), [Some(0), Some(1), Some(2)]);
    assert_eq!(pages("3, 1-2").unwrap(), [Some(2), Some(0), Some(1)]);
    assert_eq!(pages("2-").unwrap(), [Some(1), Some(2)]);
    assert!(pages("4").unwrap_err().contains("has no page 4, only 3"));
    assert!(pages("2-5").unwrap_err().contains("has no page 5, only 3"));
}
