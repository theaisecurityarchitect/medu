//! Inputs that are not documents: files handed over by somebody who wants to
//! do harm.

use std::time::{Duration, Instant};

use medu::{Error, FontBook, Limits};

struct Noise(u64);

impl Noise {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// The places of the tables in a font file: name, start, length.
fn tables(font: &[u8]) -> Vec<(String, usize, usize)> {
    let long = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().expect("four")) as usize;
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    (0..count)
        .map(|i| 12 + i * 16)
        .map(|at| {
            let name = String::from_utf8_lossy(&font[at..at + 4]).into_owned();
            (name, long(at + 8), long(at + 12))
        })
        .collect()
}

/// Changes fonts in many small ways, table by table. They are refused or used;
/// nothing panics, and nothing runs away.
#[test]
fn damaged_fonts_never_crash() {
    let fonts: [&[u8]; 3] = [
        include_bytes!("../fonts/LibertinusSerif-Regular.otf"),
        include_bytes!("../fonts/DejaVuSansMono.ttf"),
        include_bytes!("../fonts/NewCMMath-Regular.otf"),
    ];
    let text = r#""Office fi ffl AVATAR äöü 123 ½ c\u0327\u0301 עברית""#;
    let formula =
        r#"{"type":"equation","tex":"\\sqrt{\\frac{a}{b}} + \\left( \\sum_{i=1}^n x_i \\right)"}"#;
    let words = format!(r#"{{"medu":1,"content":[{text}]}}"#);
    let both = format!(r#"{{"medu":1,"content":[{text},{formula}]}}"#);
    let limits = Limits {
        max_time: Some(Duration::from_secs(5)),
        max_pages: 20,
        ..Limits::default()
    };
    let rounds: usize = std::env::var("MEDU_MUTATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let mut noise = Noise(0x2545_f491_4f6c_dd1d);
    let (mut used, mut refused, mut fine) = (0, 0, 0);
    for (i, font) in fonts.into_iter().enumerate() {
        let json = if i == 2 { &both } else { &words };
        for (name, start, length) in tables(font) {
            for round in 0..rounds {
                let mut data = font.to_vec();
                // The beginning of a table says where everything else is.
                let room = if round % 2 == 0 {
                    length.min(64)
                } else {
                    length
                };
                for _ in 0..=noise.below(6) {
                    let value = [0, 1, 0x7f, 0x80, 0xff, noise.below(256) as u8][noise.below(6)];
                    data[start + noise.below(room)] = value;
                }
                if noise.below(8) == 0 {
                    data.truncate(start + noise.below(length));
                }
                let started = Instant::now();
                let mut book = FontBook::empty();
                if book.add(data) == 0 {
                    refused += 1;
                    continue;
                }
                used += 1;
                let files = medu::Files::new();
                let input = medu::Input {
                    json,
                    data: None,
                    fonts: &book,
                    files: &files,
                    limits: &limits,
                };
                let options = medu::PageOptions {
                    format: medu::PageFormat::Svg,
                    ..Default::default()
                };
                let results = [
                    medu::render(&input).err(),
                    medu::render_pages(&input, &options, &mut |_, _, _| Ok(())).err(),
                ];
                if results[0].is_none() {
                    fine += 1;
                } else if std::env::var("SHOW").is_ok() {
                    eprintln!("{name} {:?}", results[0]);
                }
                for error in results.into_iter().flatten() {
                    assert!(
                        !matches!(&error, Error::Output(m) if m.contains("stopped unexpectedly")),
                        "{name}, round {round}: {error}"
                    );
                }
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "{name}, round {round}: {:?}",
                    started.elapsed()
                );
            }
        }
    }
    assert!(
        fine > refused && 2 * fine > used,
        "{used} used, {refused} refused, {fine} set"
    );
}

/// A PDF may not have a zero in a name, so a font with one is not taken.
#[test]
fn a_font_with_a_zero_in_its_name_is_not_taken() {
    let font = include_bytes!("../fonts/DejaVuSansMono.ttf").to_vec();
    assert_eq!(medu::FontBook::empty().add(font.clone()), 1);
    let name: Vec<u8> = "DejaVuSansMono".bytes().flat_map(|b| [0, b]).collect();
    let mut broken = font;
    let at = broken
        .windows(name.len())
        .position(|part| part == name)
        .expect("a name");
    broken[at + 1] = 0;
    assert_eq!(medu::FontBook::empty().add(broken), 0);
}

/// Each letter of this font calls parts that call others, thousands of times.
/// A PDF would hold all of that written out. The font was made for this test.
#[test]
fn a_small_font_with_endless_letters_is_refused() {
    let mut fonts = medu::FontBook::new();
    assert_eq!(fonts.add(include_bytes!("data/calls.otf").to_vec()), 1);
    let text: String = ('\u{4e00}'..='\u{4f20}').collect();
    let doc = serde_json::json!({ "medu": 1, "content": [
        { "type": "paragraph", "font": "Zz Slow", "text": text }] });
    let made = medu::render_pdf(&doc.to_string(), &fonts, &medu::Limits::default());
    let error = made.unwrap_err().to_string();
    assert!(error.contains("too many lines"), "{error}");
}
