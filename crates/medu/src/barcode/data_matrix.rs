//! Data Matrix with ECC 200 (ISO/IEC 16022), as a square.

use super::Matrix;
use super::field::Field;

/// The side, the data words, the check words of a block, the blocks, and the
/// regions in a row.
const SIZES: [(usize, usize, usize, usize, usize); 24] = [
    (10, 3, 5, 1, 1),
    (12, 5, 7, 1, 1),
    (14, 8, 10, 1, 1),
    (16, 12, 12, 1, 1),
    (18, 18, 14, 1, 1),
    (20, 22, 18, 1, 1),
    (22, 30, 20, 1, 1),
    (24, 36, 24, 1, 1),
    (26, 44, 28, 1, 1),
    (32, 62, 36, 1, 2),
    (36, 86, 42, 1, 2),
    (40, 114, 48, 1, 2),
    (44, 144, 56, 1, 2),
    (48, 174, 68, 1, 2),
    (52, 204, 42, 2, 2),
    (64, 280, 56, 2, 4),
    (72, 368, 36, 4, 4),
    (80, 456, 48, 4, 4),
    (88, 576, 56, 4, 4),
    (96, 696, 68, 4, 4),
    (104, 816, 56, 6, 4),
    (120, 1050, 68, 6, 6),
    (132, 1304, 62, 8, 6),
    (144, 1558, 62, 10, 6),
];
const PAD: u8 = 129;
const TO_C40: u8 = 230;
const TO_BYTES: u8 = 231;
pub const FNC1: u8 = 232;
const UPPER: u8 = 235;
const TO_TEXT: u8 = 239;
const ECI: u8 = 241;
const BACK: u8 = 254;

/// Digits in pairs, other characters one by one.
fn ascii(bytes: &[u8], gs1: bool, out: &mut Vec<u8>) {
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        i += 1;
        match bytes.get(i) {
            Some(next) if b.is_ascii_digit() && next.is_ascii_digit() => {
                out.push(130 + (b - b'0') * 10 + (next - b'0'));
                i += 1;
            }
            // The separator of GS1.
            _ if gs1 && b == 0x1d => out.push(FNC1),
            _ if b >= 128 => out.extend([UPPER, b - 127]),
            _ => out.push(b + 1),
        }
    }
}

/// Three characters in two words: capitals and digits, or small letters and
/// digits. What is left over goes back to single characters. `false` if a
/// byte does not fit.
fn three_in_two(bytes: &[u8], small: bool, gs1: bool, out: &mut Vec<u8>) -> bool {
    let mut values: Vec<u16> = Vec::new();
    // Where characters end whole, as values and as bytes.
    let mut whole = (0, 0);
    for (i, b) in bytes.iter().enumerate() {
        match *b {
            b' ' => values.push(3),
            b'0'..=b'9' => values.push(u16::from(b - b'0') + 4),
            b'A'..=b'Z' if !small => values.push(u16::from(b - b'A') + 14),
            b'a'..=b'z' if small => values.push(u16::from(b - b'a') + 14),
            0..=31 => values.extend([0, u16::from(*b)]),
            33..=47 => values.extend([1, u16::from(b - 33)]),
            58..=64 => values.extend([1, u16::from(b - 58) + 15]),
            91..=95 => values.extend([1, u16::from(b - 91) + 22]),
            // The other size of letters, and signs beside them.
            b'`' => values.extend([2, 0]),
            b'A'..=b'Z' => values.extend([2, u16::from(b - b'A') + 1]),
            b'a'..=b'z' => values.extend([2, u16::from(b - b'a') + 1]),
            123..=127 => values.extend([2, u16::from(b - 123) + 27]),
            _ => return false,
        }
        if values.len().is_multiple_of(3) {
            whole = (values.len(), i + 1);
        }
    }
    out.push(if small { TO_TEXT } else { TO_C40 });
    for three in values[..whole.0].as_chunks::<3>().0 {
        let n = three[0] * 1600 + three[1] * 40 + three[2] + 1;
        out.extend(n.to_be_bytes());
    }
    out.push(BACK);
    ascii(&bytes[whole.1..], gs1, out);
    true
}

fn bytes(bytes: &[u8], out: &mut Vec<u8>) {
    out.push(TO_BYTES);
    let mut run = Vec::with_capacity(bytes.len() + 2);
    if SIZES.iter().any(|s| s.1 == out.len() + 1 + bytes.len()) {
        // They fill the code up to its end.
        run.push(0);
    } else if bytes.len() >= 250 {
        run.push((bytes.len() / 250 + 249) as u8);
        run.push((bytes.len() % 250) as u8);
    } else {
        run.push(bytes.len() as u8);
    }
    run.extend(bytes);
    for b in run {
        // So that no pattern shows.
        let noise = 149 * (out.len() + 1) % 255 + 1;
        out.push(((usize::from(b) + noise) % 256) as u8);
    }
}

/// The words for a text. `gs1` says that it holds marked parts of GS1.
fn words(value: &str, gs1: bool) -> Vec<u8> {
    let mut start = Vec::new();
    if gs1 {
        start.push(FNC1);
    }
    // Without a word about it, readers take the bytes for Latin letters.
    let latin: Option<Vec<u8>> = value
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect();
    let data = latin.unwrap_or_else(|| {
        start.extend([ECI, 27]);
        value.as_bytes().to_vec()
    });
    let mut best: Option<Vec<u8>> = None;
    for way in 0..4 {
        let mut out = start.clone();
        match way {
            0 => ascii(&data, gs1, &mut out),
            // These would lose the separators.
            _ if gs1 => continue,
            1 | 2 if !three_in_two(&data, way == 2, gs1, &mut out) => continue,
            1 | 2 => {}
            _ => bytes(&data, &mut out),
        }
        if best.as_ref().is_none_or(|b| out.len() < b.len()) {
            best = Some(out);
        }
    }
    best.unwrap_or_default()
}

pub fn data_matrix(value: &str, gs1: bool) -> Result<Matrix, String> {
    if value.is_empty() {
        return Err("a Data Matrix code needs a text".into());
    }
    if value.len() > 4000 {
        return Err(
            "the text is too long for a Data Matrix code, which holds at most 1556 bytes".into(),
        );
    }
    let mut words = words(value, gs1);
    let Some((side, data, checks, blocks, regions)) =
        SIZES.into_iter().find(|s| s.1 >= words.len())
    else {
        return Err(format!(
            "the text is too long for a Data Matrix code: it needs {} words of at most 1558",
            words.len()
        ));
    };
    if words.len() < data {
        words.push(PAD);
    }
    while words.len() < data {
        let noise = 149 * (words.len() + 1) % 253 + 1;
        let n = usize::from(PAD) + noise;
        words.push(if n > 254 { n - 254 } else { n } as u8);
    }
    let field = Field::new(256, 0x12d);
    let mut all: Vec<u8> = words.clone();
    all.resize(data + checks * blocks, 0);
    for b in 0..blocks {
        let own = words.iter().skip(b).step_by(blocks).map(|w| u16::from(*w));
        // In the largest size the checks begin with the ninth block.
        let to = if side == 144 { (b + 2) % 10 } else { b };
        for (i, c) in field.checks(own, checks).into_iter().enumerate() {
            all[data + i * blocks + to] = c as u8;
        }
    }
    let inner = side / regions - 2;
    let places = places(inner * regions);
    let mut m = Matrix::new(side, side);
    for y in 0..side {
        for x in 0..side {
            let (rx, ry) = (x % (inner + 2), y % (inner + 2));
            m.dark[y * side + x] = if rx == 0 || ry == inner + 1 {
                // The solid edges left and below.
                true
            } else if ry == 0 {
                rx % 2 == 0
            } else if rx == inner + 1 {
                ry % 2 == 1
            } else {
                let at = |v: usize| v / (inner + 2) * inner + v % (inner + 2) - 1;
                match places[at(y) * inner * regions + at(x)] {
                    Place::Bit(word, bit) => all.get(word).is_some_and(|w| w >> (7 - bit) & 1 == 1),
                    Place::Dark => true,
                    Place::Free => false,
                }
            };
        }
    }
    Ok(m)
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Free,
    Dark,
    /// A word and its bit, counted from the highest.
    Bit(usize, usize),
}

/// Which bit stands where, in a square without the edges of the regions.
fn places(n: usize) -> Vec<Place> {
    let size = n as isize;
    let mut out = vec![Place::Free; n * n];
    let set = |out: &mut Vec<Place>, mut y: isize, mut x: isize, word: usize, bit: usize| {
        if y < 0 {
            y += size;
            x += 4 - (size + 4) % 8;
        }
        if x < 0 {
            x += size;
            y += 4 - (size + 4) % 8;
        }
        out[(y * size + x) as usize] = Place::Bit(word, bit);
    };
    // The usual shape of a word, by its lower right corner.
    let usual = [
        (-2, -2),
        (-2, -1),
        (-1, -2),
        (-1, -1),
        (-1, 0),
        (0, -2),
        (0, -1),
        (0, 0),
    ];
    let mut word = 0;
    let (mut y, mut x) = (4, 0);
    loop {
        // Four shapes for the corners; a negative place counts from the end.
        let corner: Option<[(isize, isize); 8]> = if y == size && x == 0 {
            Some([
                (-1, 0),
                (-1, 1),
                (-1, 2),
                (0, -2),
                (0, -1),
                (1, -1),
                (2, -1),
                (3, -1),
            ])
        } else if y == size - 2 && x == 0 && size % 4 != 0 {
            Some([
                (-3, 0),
                (-2, 0),
                (-1, 0),
                (0, -4),
                (0, -3),
                (0, -2),
                (0, -1),
                (1, -1),
            ])
        } else if y == size - 2 && x == 0 && size % 8 == 4 {
            Some([
                (-3, 0),
                (-2, 0),
                (-1, 0),
                (0, -2),
                (0, -1),
                (1, -1),
                (2, -1),
                (3, -1),
            ])
        } else if y == size + 4 && x == 2 && size % 8 == 0 {
            Some([
                (-1, 0),
                (-1, -1),
                (0, -3),
                (0, -2),
                (0, -1),
                (1, -3),
                (1, -2),
                (1, -1),
            ])
        } else {
            None
        };
        if let Some(corner) = corner {
            for (bit, (cy, cx)) in corner.into_iter().enumerate() {
                let end = |v: isize| if v < 0 { size + v } else { v };
                set(&mut out, end(cy), end(cx), word, bit);
            }
            word += 1;
        }
        let free = |out: &[Place], y: isize, x: isize| out[(y * size + x) as usize] == Place::Free;
        let put = |out: &mut Vec<Place>, word: &mut usize, y: isize, x: isize| {
            for (bit, (dy, dx)) in usual.into_iter().enumerate() {
                set(out, y + dy, x + dx, *word, bit);
            }
            *word += 1;
        };
        // Up to the right, then down to the left.
        loop {
            if y < size && x >= 0 && free(&out, y, x) {
                put(&mut out, &mut word, y, x);
            }
            (y, x) = (y - 2, x + 2);
            if y < 0 || x >= size {
                break;
            }
        }
        (y, x) = (y + 1, x + 3);
        loop {
            if y >= 0 && x < size && free(&out, y, x) {
                put(&mut out, &mut word, y, x);
            }
            (y, x) = (y + 2, x - 2);
            if y >= size || x < 0 {
                break;
            }
        }
        (y, x) = (y + 3, x + 1);
        if y >= size && x >= size {
            break;
        }
    }
    // Some sizes leave a corner over.
    if out[n * n - 1] == Place::Free {
        out[n * n - 1] = Place::Dark;
        out[n * n - n - 2] = Place::Dark;
    }
    out
}
