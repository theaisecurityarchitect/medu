//! QR codes and bar codes, from the text to the outline of the dark parts.
//!
//! The tables and rules are those of ISO/IEC 18004 (QR), 16022 (Data Matrix),
//! 24778 (Aztec), 15438 (PDF417), 15417 (Code 128), 15420 (EAN and UPC), 16388
//! (Code 39) and 16390 (Interleaved 2 of 5), and the General Specifications of
//! GS1.

mod aztec;
mod data_matrix;
mod field;
mod pdf417;

use crate::frame::PathItem;
use crate::geom::{Point, Size};

/// The kind of a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// QR code.
    Qr,
    /// Code 128: letters, digits and signs.
    Code128,
    /// EAN-13, the number of an article.
    Ean13,
    /// EAN-8, the short number of an article.
    Ean8,
    /// UPC-A, the number of an article in North America.
    UpcA,
    /// Code 39: capitals, digits and a few signs.
    Code39,
    /// Interleaved 2 of 5: digits in pairs.
    Itf,
    /// ITF-14, the number of a trading unit.
    Itf14,
    /// GS1-128: Code 128 with marked parts, as on pallets.
    Gs1128,
    /// Data Matrix.
    DataMatrix,
    /// Data Matrix, lying: for pipes, circuit boards and narrow labels.
    WideDataMatrix,
    /// Data Matrix with marked parts of GS1, as on packs of medicine.
    Gs1DataMatrix,
    /// The same, lying.
    WideGs1DataMatrix,
    /// Aztec, as on tickets.
    Aztec,
    /// PDF417, as on boarding passes.
    Pdf417,
}

/// How much of a square code may be lost: about 7, 15, 25 or 30 percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// About 7 %.
    Low,
    /// About 15 %.
    Medium,
    /// About 25 %.
    Quartile,
    /// About 30 %.
    High,
}

/// A finished code. Everything is counted in modules, the width of the
/// thinnest bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// The width without the free space.
    pub width: usize,
    /// The height, or `None` for bars, which are as long as one likes.
    pub height: Option<usize>,
    /// The free space a reader needs: left, right, and above and below.
    pub quiet: (usize, usize, usize),
    /// What it says, for those who cannot see it.
    pub words: String,
    /// The outlines of the dark parts; of bars their start and end.
    loops: Vec<Vec<(u16, u16)>>,
    bars: Vec<(usize, usize)>,
    /// What people read under the bars: texts, each with the middle of its
    /// place, and whether the bars at its place are shorter.
    pub below: Vec<(f64, String)>,
    /// Between which places bars are shorter to leave room for the digits.
    short: Vec<(usize, usize)>,
    /// Whether a bar runs along the ends of the bars, above and below, so
    /// that a slanted look across them does not read a part of the number.
    pub bearers: bool,
}

impl Symbol {
    /// Makes the code for a text.
    pub fn new(kind: Kind, level: Level, value: &str) -> Result<Self, String> {
        let matrix = |m: Matrix, quiet: usize| Self::of_matrix(&m, quiet);
        // The number with the check digit that was left out.
        let mut whole = None;
        let (name, mut symbol) = match kind {
            Kind::Qr => ("QR code", matrix(qr(value, level)?, 4)),
            Kind::DataMatrix | Kind::WideDataMatrix => (
                "Data Matrix code",
                matrix(
                    data_matrix::data_matrix(value, false, kind == Kind::WideDataMatrix)?,
                    1,
                ),
            ),
            Kind::Gs1DataMatrix | Kind::WideGs1DataMatrix => (
                "GS1 Data Matrix code",
                matrix(
                    data_matrix::data_matrix(
                        &gs1(value)?.0,
                        true,
                        kind == Kind::WideGs1DataMatrix,
                    )?,
                    1,
                ),
            ),
            Kind::Aztec => ("Aztec code", matrix(aztec::aztec(value, level)?, 1)),
            Kind::Pdf417 => ("PDF417 code", matrix(pdf417::pdf417(value, level)?, 2)),
            Kind::Code128 => (
                "Code 128",
                Self::of_bars(&code128(value, false)?, (10, 10)).with_text(value),
            ),
            Kind::Gs1128 => {
                let (data, shown) = gs1(value)?;
                // So many characters are allowed, and no more than 165 mm.
                if data.len() > 48 {
                    return Err(format!(
                        "GS1-128 holds at most 48 characters, but there are {}; \"gs1-datamatrix\" holds more",
                        data.len()
                    ));
                }
                (
                    "GS1-128",
                    Self::of_bars(&code128(&data, true)?, (10, 10)).with_text(&shown),
                )
            }
            Kind::Code39 => (
                "Code 39",
                Self::of_bars(&code39(value)?, (10, 10)).with_text(value),
            ),
            Kind::Itf => (
                "Interleaved 2 of 5",
                Self::of_bars(&itf(&even_digits(value)?), (10, 10)).with_text(value),
            ),
            Kind::Itf14 => {
                let digits = digits_with_check::<14>("ITF-14", value)?;
                let d = written(&digits);
                whole = Some(d.clone());
                let shown = [&d[..1], &d[1..3], &d[3..8], &d[8..13], &d[13..]].join(" ");
                let mut s = Self::of_bars(&itf(&digits), (10, 10)).with_text(&shown);
                s.bearers = true;
                ("ITF-14", s)
            }
            Kind::Ean13 => {
                let d = digits_with_check::<13>("EAN-13", value)?;
                whole = Some(written(&d));
                let mut s = Self::of_bars(&ean(&d), (11, 7));
                s.digits(-7.0, &d[..1]);
                s.digits(3.0, &d[1..7]);
                s.digits(50.0, &d[7..]);
                s.short = vec![(3, 45), (50, 92)];
                ("EAN-13", s)
            }
            Kind::UpcA => {
                let d = digits_with_check::<12>("UPC-A", value)?;
                whole = Some(written(&d));
                let mut s = Self::of_bars(&ean(&upc(&d)), (9, 9));
                s.digits(-8.0, &d[..1]);
                s.digits(10.0, &d[1..6]);
                s.digits(50.0, &d[6..11]);
                s.digits(96.0, &d[11..]);
                s.short = vec![(10, 45), (50, 85)];
                ("UPC-A", s)
            }
            Kind::Ean8 => {
                let d = digits_with_check::<8>("EAN-8", value)?;
                whole = Some(written(&d));
                let mut s = Self::of_bars(&ean(&d), (7, 7));
                s.digits(3.0, &d[..4]);
                s.digits(36.0, &d[4..]);
                s.short = vec![(3, 31), (36, 64)];
                ("EAN-8", s)
            }
        };
        let value = whole.as_deref().unwrap_or(value);
        let mut shown: String = value.chars().take(200).collect();
        if shown.len() < value.len() {
            shown.push('…');
        }
        symbol.words = format!("{name}: {shown}");
        Ok(symbol)
    }

    /// A measure of the room it takes.
    pub fn cost(&self) -> usize {
        self.width * self.height.unwrap_or(1)
    }

    fn of_matrix(m: &Matrix, quiet: usize) -> Self {
        Self {
            width: m.size,
            height: Some(m.dark.len() / m.size),
            quiet: (quiet, quiet, quiet),
            words: String::new(),
            loops: outline(m),
            bars: Vec::new(),
            below: Vec::new(),
            short: Vec::new(),
            bearers: false,
        }
    }

    /// Writes digits below their bars, from a place on.
    fn digits(&mut self, from: f64, digits: &[u8]) {
        for (i, d) in digits.iter().enumerate() {
            let middle = from + 7.0 * i as f64 + 3.5;
            self.below.push((middle, d.to_string()));
        }
    }

    /// Writes a text below the middle.
    fn with_text(mut self, text: &str) -> Self {
        self.below = vec![(self.width as f64 / 2.0, text.trim().to_owned())];
        self
    }

    /// The room digits need that stand beside the bars, in modules: left,
    /// right, and above and below.
    pub fn overhang(&self) -> (usize, usize, usize) {
        if !self.has_digits() {
            return (0, 0, 0);
        }
        let middles = || self.below.iter().map(|(m, _)| *m);
        let left = middles().fold(0.0, |a: f64, m| a.max(4.0 - m));
        let right = middles().fold(0.0, |a: f64, m| a.max(m + 4.0 - self.width as f64));
        (left.ceil() as usize, right.ceil() as usize, 0)
    }

    /// Whether the text below is made of digits that each have their place.
    pub fn has_digits(&self) -> bool {
        !self.short.is_empty()
    }

    /// `widths` are those of bars and gaps in turn, beginning with a bar.
    fn of_bars(widths: &[u8], (left, right): (usize, usize)) -> Self {
        let mut at = 0;
        let mut bars = Vec::new();
        for (i, w) in widths.iter().enumerate() {
            let end = at + usize::from(*w);
            if i % 2 == 0 {
                bars.push((at, end));
            }
            at = end;
        }
        Self {
            width: at,
            height: None,
            quiet: (left, right, 0),
            words: String::new(),
            loops: Vec::new(),
            bars,
            below: Vec::new(),
            short: Vec::new(),
            bearers: false,
        }
    }

    /// The outline for a module of the given size, with its top-left corner
    /// at `at`. `height` is the length of bars, and `digits` by how much they
    /// are shorter where digits stand below.
    pub fn path(&self, at: Point, module: f64, height: f64, digits: f64) -> Vec<PathItem> {
        let mut out = Vec::new();
        for l in &self.loops {
            out.extend(crate::curve::closed(l.iter().map(|(x, y)| {
                at + Point::new(f64::from(*x) * module, f64::from(*y) * module)
            })));
        }
        for (a, b) in &self.bars {
            let short = self.short.iter().any(|(from, to)| a >= from && b <= to);
            let height = if short { height - digits } else { height };
            let (a, b) = (*a as f64 * module, *b as f64 * module);
            let mut bar = crate::frame::Shape::rect(
                Size::new(b - a, height),
                crate::paint::Paint::Solid(crate::geom::Color::BLACK),
            )
            .path;
            crate::curve::shift(&mut bar, at + Point::new(a, 0.0));
            out.extend(bar);
        }
        if self.bearers {
            let thick = (2.0 * module).min(height / 4.0);
            let size = Size::new(self.width as f64 * module, thick);
            for y in [0.0, height - thick] {
                let mut bar = crate::frame::rect_path(size);
                crate::curve::shift(&mut bar, at + Point::new(0.0, y));
                out.extend(bar);
            }
        }
        out
    }
}

/// Walks around the dark parts, so that no seams show between modules.
fn outline(m: &Matrix) -> Vec<Vec<(u16, u16)>> {
    let n = m.size;
    let high = m.dark.len() / n;
    let dark = |x: usize, y: usize| x < n && y < high && m.get(x, y);
    // The edges leaving each corner, as bits: right, down, left, up. The dark
    // side is always on the right hand.
    let mut edges = vec![0u8; (n + 1) * (high + 1)];
    let at = |x: usize, y: usize| y * (n + 1) + x;
    for y in 0..high {
        for x in 0..n {
            if !m.get(x, y) {
                continue;
            }
            if y == 0 || !dark(x, y - 1) {
                edges[at(x, y)] |= 1;
            }
            if !dark(x + 1, y) {
                edges[at(x + 1, y)] |= 2;
            }
            if !dark(x, y + 1) {
                edges[at(x + 1, y + 1)] |= 4;
            }
            if x == 0 || !dark(x - 1, y) {
                edges[at(x, y + 1)] |= 8;
            }
        }
    }
    let mut loops = Vec::new();
    for start in 0..edges.len() {
        while edges[start] & 1 != 0 {
            let (mut here, mut way) = (start, 0usize);
            let mut corners = vec![here];
            loop {
                edges[here] &= !(1 << way);
                here = match way {
                    0 => here + 1,
                    1 => here + n + 1,
                    2 => here - 1,
                    _ => here - n - 1,
                };
                if here == start {
                    break;
                }
                let Some(next) = [1, 0, 3]
                    .map(|turn| (way + turn) % 4)
                    .into_iter()
                    .find(|w| edges[here] & (1 << w) != 0)
                else {
                    break;
                };
                if next != way {
                    corners.push(here);
                }
                way = next;
            }
            loops.push(
                corners
                    .into_iter()
                    .map(|c| ((c % (n + 1)) as u16, (c / (n + 1)) as u16))
                    .collect(),
            );
        }
    }
    loops
}

// ---- QR ----

/// Check bytes per block, by level and version.
const CHECK: [[u8; 40]; 4] = [
    [
        7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30,
        30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30,
        30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];
/// Blocks, by level and version.
const BLOCKS: [[u8; 40]; 4] = [
    [
        1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13,
        14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
    ],
    [
        1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23,
        25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29,
        34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35,
        37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];
const LEVELS: [Level; 4] = [Level::Low, Level::Medium, Level::Quartile, Level::High];
const LETTERS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

struct Matrix {
    /// The width.
    size: usize,
    dark: Vec<bool>,
    /// Modules that belong to the frame of the code and not to the data.
    fixed: Vec<bool>,
}

impl Matrix {
    fn new(width: usize, height: usize) -> Self {
        Self {
            size: width,
            dark: vec![false; width * height],
            fixed: Vec::new(),
        }
    }

    fn get(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.size + x]
    }

    fn fix(&mut self, x: usize, y: usize, dark: bool) {
        let at = y * self.size + x;
        self.dark[at] = dark;
        self.fixed[at] = true;
    }
}

/// Bytes for data and checks together.
fn all_bytes(version: usize) -> usize {
    let mut bits = (16 * version + 128) * version + 64;
    if version >= 2 {
        let n = version / 7 + 2;
        bits -= (25 * n - 10) * n - 55;
        if version >= 7 {
            bits -= 36;
        }
    }
    bits / 8
}

fn data_bytes(version: usize, level: Level) -> usize {
    let (l, v) = (level as usize, version - 1);
    all_bytes(version) - usize::from(CHECK[l][v]) * usize::from(BLOCKS[l][v])
}

fn times(a: u8, b: u8) -> u8 {
    let mut out = 0u16;
    for i in (0..8).rev() {
        out = (out << 1) ^ ((out >> 7) * 0x11d);
        out ^= u16::from((b >> i) & 1) * u16::from(a);
    }
    out as u8
}

/// The check bytes of a block (Reed-Solomon).
fn checks(data: &[u8], count: usize) -> Vec<u8> {
    let mut divisor = vec![0u8; count];
    divisor[count - 1] = 1;
    let mut root = 1;
    for _ in 0..count {
        for i in 0..count {
            divisor[i] = times(divisor[i], root);
            if i + 1 < count {
                divisor[i] ^= divisor[i + 1];
            }
        }
        root = times(root, 2);
    }
    let mut rest = vec![0u8; count];
    for b in data {
        let factor = b ^ rest[0];
        rest.rotate_left(1);
        rest[count - 1] = 0;
        for (r, d) in rest.iter_mut().zip(&divisor) {
            *r ^= times(*d, factor);
        }
    }
    rest
}

struct Bits(Vec<bool>);

impl Bits {
    fn push(&mut self, value: usize, count: usize) {
        self.0.extend((0..count).rev().map(|i| value >> i & 1 == 1));
    }
}

fn qr(value: &str, least: Level) -> Result<Matrix, String> {
    if value.is_empty() {
        return Err("a QR code needs a text".into());
    }
    let letter = |b: u8| LETTERS.bytes().position(|l| l == b);
    // How the text is packed: digits, capitals, or any bytes.
    // Bytes are Latin-1 unless the code says that they are UTF-8. The banks'
    // code for transfers says so itself, in a way of its own.
    let announce = !value.is_ascii() && !value.starts_with("BCD\n") && !value.starts_with("BCD\r");
    let notice = if announce { 12 } else { 0 };
    let (mode, lengths, count, payload) = if value.bytes().all(|b| b.is_ascii_digit()) {
        let n = value.len();
        (1, [10, 12, 14], n, n / 3 * 10 + [0, 4, 7][n % 3])
    } else if value.bytes().all(|b| letter(b).is_some()) {
        let n = value.len();
        (2, [9, 11, 13], n, n / 2 * 11 + n % 2 * 6)
    } else {
        (4, [8, 16, 16], value.len(), value.len() * 8)
    };
    let length_bits =
        |version: usize| lengths[usize::from(version > 9) + usize::from(version > 26)];
    let fits = |version: usize, level: Level| {
        count < 1 << length_bits(version)
            && notice + 4 + length_bits(version) + payload <= data_bytes(version, level) * 8
    };
    let Some(version) = (1..=40).find(|v| fits(*v, least)) else {
        let bits = data_bytes(40, least) * 8 - notice - 4 - length_bits(40);
        let (most, what) = match mode {
            1 => (
                bits / 10 * 3
                    + [0, 1, 2][usize::from(bits % 10 >= 4) + usize::from(bits % 10 >= 7)],
                "digits",
            ),
            2 => (bits / 11 * 2 + usize::from(bits % 11 >= 6), "characters"),
            _ => (bits / 8, "bytes"),
        };
        return Err(format!(
            "the text is too long for a QR code: it has {count} {what}, and with this level {most} fit at most"
        ));
    };
    // More safety costs nothing if there is room left.
    let level = LEVELS
        .into_iter()
        .rev()
        .find(|l| fits(version, *l))
        .unwrap_or(least);

    let mut bits = Bits(Vec::new());
    if announce {
        // A notice of the set of characters; 26 is UTF-8.
        bits.push(7, 4);
        bits.push(26, 8);
    }
    bits.push(mode, 4);
    bits.push(count, length_bits(version));
    match mode {
        1 => {
            for part in value.as_bytes().chunks(3) {
                let n = part.iter().fold(0, |n, b| n * 10 + usize::from(b - b'0'));
                bits.push(n, part.len() * 3 + 1);
            }
        }
        2 => {
            for part in value.as_bytes().chunks(2) {
                let n = part.iter().fold(0, |n, b| n * 45 + letter(*b).unwrap_or(0));
                bits.push(n, part.len() * 5 + 1);
            }
        }
        _ => value.bytes().for_each(|b| bits.push(usize::from(b), 8)),
    }
    let room = data_bytes(version, level);
    bits.push(0, (room * 8 - bits.0.len()).min(4));
    bits.push(0, bits.0.len().wrapping_neg() % 8);
    let mut data: Vec<u8> = bits
        .0
        .chunks(8)
        .map(|c| c.iter().fold(0, |b, bit| b << 1 | u8::from(*bit)))
        .collect();
    data.extend([0xec, 0x11].into_iter().cycle().take(room - data.len()));

    // Blocks with their checks, woven into each other.
    let (l, v) = (level as usize, version - 1);
    let (blocks, check) = (usize::from(BLOCKS[l][v]), usize::from(CHECK[l][v]));
    let short = room / blocks;
    let longer = room % blocks;
    let mut parts = Vec::with_capacity(blocks);
    let mut rest = &data[..];
    for i in 0..blocks {
        let (part, r) = rest.split_at(short + usize::from(i >= blocks - longer));
        parts.push((part, checks(part, check)));
        rest = r;
    }
    let mut stream = Vec::with_capacity(all_bytes(version));
    for i in 0..=short {
        stream.extend(parts.iter().filter_map(|(d, _)| d.get(i)));
    }
    for i in 0..check {
        stream.extend(parts.iter().map(|(_, c)| c[i]));
    }

    let mut m = frame_of(version);
    place(&mut m, &stream);
    let mut best: Option<(usize, Matrix)> = None;
    for mask in 0..8 {
        let mut tried = Matrix {
            size: m.size,
            dark: m.dark.clone(),
            fixed: m.fixed.clone(),
        };
        apply_mask(&mut tried, mask);
        write_format(&mut tried, level, mask);
        let cost = penalty(&tried);
        if best.as_ref().is_none_or(|(c, _)| cost < *c) {
            best = Some((cost, tried));
        }
    }
    Ok(best.map_or(m, |(_, m)| m))
}

/// The parts every code of a version has.
fn frame_of(version: usize) -> Matrix {
    let size = version * 4 + 17;
    let mut m = Matrix {
        size,
        dark: vec![false; size * size],
        fixed: vec![false; size * size],
    };
    for i in 0..size {
        m.fix(6, i, i % 2 == 0);
        m.fix(i, 6, i % 2 == 0);
    }
    for (cx, cy) in [(3, 3), (size - 4, 3), (3, size - 4)] {
        for y in (cy as isize - 4)..=(cy as isize + 4) {
            for x in (cx as isize - 4)..=(cx as isize + 4) {
                let (Ok(ux), Ok(uy)) = (usize::try_from(x), usize::try_from(y)) else {
                    continue;
                };
                if ux < size && uy < size {
                    let d = ux.abs_diff(cx).max(uy.abs_diff(cy));
                    m.fix(ux, uy, d != 2 && d != 4);
                }
            }
        }
    }
    if version >= 2 {
        let n = version / 7 + 2;
        let step = if version == 32 {
            26
        } else {
            (version * 4 + n * 2 + 1) / (n * 2 - 2) * 2
        };
        let mut places = vec![6];
        places.extend((0..n - 1).rev().map(|i| size - 7 - i * step));
        for (i, cx) in places.iter().enumerate() {
            for (j, cy) in places.iter().enumerate() {
                // Not where the large squares are.
                if (i, j) == (0, 0) || (i, j) == (0, n - 1) || (i, j) == (n - 1, 0) {
                    continue;
                }
                for y in cy - 2..=cy + 2 {
                    for x in cx - 2..=cx + 2 {
                        m.fix(x, y, x.abs_diff(*cx).max(y.abs_diff(*cy)) != 1);
                    }
                }
            }
        }
    }
    if version >= 7 {
        let mut rest = version;
        for _ in 0..12 {
            rest = (rest << 1) ^ ((rest >> 11) * 0x1f25);
        }
        let bits = version << 12 | rest;
        for i in 0..18 {
            let (a, b) = (size - 11 + i % 3, i / 3);
            m.fix(a, b, bits >> i & 1 == 1);
            m.fix(b, a, bits >> i & 1 == 1);
        }
    }
    // Keeps the places of the format; they are written with the mask.
    write_format(&mut m, Level::Low, 0);
    m
}

fn write_format(m: &mut Matrix, level: Level, mask: usize) {
    let level = match level {
        Level::Low => 1,
        Level::Medium => 0,
        Level::Quartile => 3,
        Level::High => 2,
    };
    let data = level << 3 | mask;
    let mut rest = data;
    for _ in 0..10 {
        rest = (rest << 1) ^ ((rest >> 9) * 0x537);
    }
    let bits = (data << 10 | rest) ^ 0x5412;
    let bit = |i: usize| bits >> i & 1 == 1;
    let size = m.size;
    for i in 0..6 {
        m.fix(8, i, bit(i));
    }
    m.fix(8, 7, bit(6));
    m.fix(8, 8, bit(7));
    m.fix(7, 8, bit(8));
    for i in 9..15 {
        m.fix(14 - i, 8, bit(i));
    }
    for i in 0..8 {
        m.fix(size - 1 - i, 8, bit(i));
    }
    for i in 8..15 {
        m.fix(8, size + i - 15, bit(i));
    }
    m.fix(8, size - 8, true);
}

/// Fills in the data, up and down in columns of two from the right.
fn place(m: &mut Matrix, stream: &[u8]) {
    let size = m.size;
    let mut bits = stream
        .iter()
        .flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 == 1));
    let mut up = true;
    for right in (1..size).rev().step_by(2) {
        // The column of the dotted line is left out.
        let right = if right <= 6 { right - 1 } else { right };
        for i in 0..size {
            let y = if up { size - 1 - i } else { i };
            for x in [right, right - 1] {
                let at = y * size + x;
                if !m.fixed[at] {
                    m.dark[at] = bits.next().unwrap_or(false);
                }
            }
        }
        up = !up;
    }
}

fn apply_mask(m: &mut Matrix, mask: usize) {
    for y in 0..m.size {
        for x in 0..m.size {
            let flip = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => (x / 3 + y / 2) % 2 == 0,
                5 => x * y % 2 + x * y % 3 == 0,
                6 => (x * y % 2 + x * y % 3) % 2 == 0,
                _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
            };
            let at = y * m.size + x;
            if flip && !m.fixed[at] {
                m.dark[at] = !m.dark[at];
            }
        }
    }
}

/// How hard a code is to read, after the rules of the standard.
fn penalty(m: &Matrix) -> usize {
    let n = m.size;
    let mut cost = 0;
    for turned in [false, true] {
        let get = |a: usize, b: usize| if turned { m.get(b, a) } else { m.get(a, b) };
        for b in 0..n {
            let mut run = 0;
            // The last eleven modules, as bits.
            let mut last = 0u32;
            for a in 0..n {
                let dark = get(a, b);
                run = if a > 0 && dark == get(a - 1, b) {
                    run + 1
                } else {
                    1
                };
                cost += match run {
                    5 => 3,
                    6.. => 1,
                    _ => 0,
                };
                last = (last << 1 | u32::from(dark)) & 0x7ff;
                if a >= 10 && (last == 0b101_1101_0000 || last == 0b000_0101_1101) {
                    cost += 40;
                }
            }
        }
    }
    for y in 1..n {
        for x in 1..n {
            let d = m.get(x, y);
            if d == m.get(x - 1, y) && d == m.get(x, y - 1) && d == m.get(x - 1, y - 1) {
                cost += 3;
            }
        }
    }
    let dark = m.dark.iter().filter(|d| **d).count();
    let all = n * n;
    cost + (dark * 20).abs_diff(all * 10) / all * 10
}

// ---- bars ----

/// Widths of bars and gaps of Code 128, by value; 103 to 105 start a code.
const CODE128: [[u8; 6]; 106] = {
    let digits = b"212222222122222221121223121322131222122213122312132212221213221312231212112232122132122231113222123122123221223211221132221231213212223112312131311222321122321221312212322112322211212123212321232121111323131123131321112313132113132311211313231113231311112133112331132131113123113321133121313121211331231131213113213311213131311123311321331121312113312311332111314111221411431111111224111422121124121421141122141221112214112412122114122411142112142211241211221114413111241112134111111242121142121241114212124112124211411212421112421211212141214121412121111143111341131141114113114311411113411311113141114131311141411131211412211214211232";
    let mut out = [[0; 6]; 106];
    let mut i = 0;
    while i < 106 * 6 {
        out[i / 6][i % 6] = digits[i] - b'0';
        i += 1;
    }
    out
};
/// The longest text in bars; more could not be read in one go.
const MAX_BARS_TEXT: usize = 80;

/// `marked` begins with the sign that says that GS1 gave the parts their
/// meaning. The same sign ends a part.
fn code128(value: &str, marked: bool) -> Result<Vec<u8>, String> {
    const FNC1: usize = 102;
    let text = value.as_bytes();
    if text.is_empty() {
        return Err("a bar code needs a text".into());
    }
    if let Some(c) = value
        .chars()
        .find(|c| !matches!(c, ' '..='~') && !(marked && *c == PART))
    {
        return Err(format!(
            "\"{}\" cannot stand in Code 128, which knows the letters A to Z, digits and simple signs; a \"qr\" code can hold it",
            c.escape_debug()
        ));
    }
    if text.len() > MAX_BARS_TEXT {
        return Err(format!(
            "a bar code holds at most {MAX_BARS_TEXT} characters; a \"qr\" code can hold more"
        ));
    }
    // Two digits fit into one sign where enough of them stand together.
    let digits = |at: usize| text[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut values: Vec<usize> = Vec::new();
    let mut at = 0;
    let mut pairs = false;
    while at < text.len() {
        let run = digits(at);
        if pairs && run >= 2 {
            values.push(usize::from(text[at] - b'0') * 10 + usize::from(text[at + 1] - b'0'));
            at += 2;
            continue;
        }
        let worth = if at == 0 && run == text.len() {
            run >= 2 && run % 2 == 0 || run >= 4
        } else if at == 0 || at + run == text.len() {
            run >= 4
        } else {
            run >= 6
        };
        // With an odd number the first digit stands alone, except at the
        // start, where the last one does.
        let want = !pairs && worth && (run % 2 == 0 || at == 0);
        if at == 0 {
            values.push(if want { 105 } else { 104 });
            if marked {
                values.push(FNC1);
            }
        } else if want != pairs {
            values.push(if want { 99 } else { 100 });
        }
        pairs = want;
        if !pairs {
            values.push(match text[at] {
                b if b == PART as u8 => FNC1,
                b => usize::from(b - b' '),
            });
            at += 1;
        }
    }
    let sum = values
        .iter()
        .enumerate()
        .map(|(i, v)| i.max(1) * v)
        .sum::<usize>();
    values.push(sum % 103);
    let mut out: Vec<u8> = values.iter().flat_map(|v| CODE128[*v]).collect();
    out.extend([2, 3, 3, 1, 1, 1, 2]);
    Ok(out)
}

/// The number with its check digit. All numbers of GS1 have the same kind.
fn digits_with_check<const N: usize>(name: &str, value: &str) -> Result<[u8; N], String> {
    let given: Vec<u8> = value
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'-'))
        .collect();
    if !given.iter().all(u8::is_ascii_digit) || !(given.len() == N || given.len() == N - 1) {
        return Err(format!(
            "an {name} has {N} digits, or {} without the check digit",
            N - 1
        )
        .replace("an UPC", "a UPC"));
    }
    let mut out = [0; N];
    for (o, g) in out.iter_mut().zip(&given) {
        *o = g - b'0';
    }
    let check = check_digit(&out[..N - 1]);
    if given.len() == N && out[N - 1] != check {
        return Err(format!(
            "the check digit of the {name} is wrong: it ends in {}, but should end in {check}",
            out[N - 1]
        ));
    }
    out[N - 1] = check;
    Ok(out)
}

fn check_digit(digits: &[u8]) -> u8 {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| u32::from(*d) * if i % 2 == 0 { 3 } else { 1 })
        .sum();
    ((10 - sum % 10) % 10) as u8
}

fn written(digits: &[u8]) -> String {
    digits.iter().map(|d| char::from(b'0' + d)).collect()
}

/// UPC-A is an EAN-13 that begins with a zero.
fn upc(digits: &[u8; 12]) -> [u8; 13] {
    let mut out = [0; 13];
    out[1..].copy_from_slice(digits);
    out
}

// ---- GS1 ----

/// Ends a part whose length is not fixed.
const PART: char = '\u{1d}';

/// How many digits an identifier of GS1 has, by its first two. `None` if
/// GS1 has given none that begin so.
fn identifier_digits(two: &str) -> Option<usize> {
    Some(match two {
        "23" | "24" | "25" | "40" | "41" | "42" | "71" => 3,
        "31" | "32" | "33" | "34" | "35" | "36" | "39" | "43" | "70" | "72" | "80" | "81"
        | "82" => 4,
        "00" | "01" | "02" | "03" | "10" | "11" | "12" | "13" | "15" | "16" | "17" | "20"
        | "21" | "22" | "30" | "37" => 2,
        _ if two.starts_with('9') => 2,
        _ => return None,
    })
}

/// Whether a sign is one of the 82 that the texts of GS1 are made of.
fn in_gs1(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!\"%&'()*+,-./:;<=>?_".contains(&b)
}

/// Whether six digits are a year, a month and a day. The day may be 00.
fn is_date(text: &str) -> bool {
    let number = |r: std::ops::Range<usize>| text.get(r).and_then(|t| t.parse::<u8>().ok());
    matches!((number(2..4), number(4..6)), (Some(1..=12), Some(0..=31)))
}

/// The text of a code for parts such as `(01)04012345678901(10)AB1`, and how
/// people read it. What the numbers in brackets mean is set by GS1; here only
/// the form is looked at.
fn gs1(value: &str) -> Result<(String, String), String> {
    let hint = "write each part with its identifier in brackets, such as \"(01)04012345678901(17)271231(10)AB1\"";
    let mut rest = value.trim();
    // The largest code holds 3116 digits.
    if rest.len() > 5000 {
        return Err("a code of GS1 cannot hold so much".into());
    }
    let (mut data, mut shown) = (String::new(), String::new());
    if !rest.starts_with('(') {
        return Err(hint.into());
    }
    let mut open = false;
    while !rest.is_empty() {
        let Some((id, after)) = rest.strip_prefix('(').and_then(|r| r.split_once(')')) else {
            return Err(hint.into());
        };
        if !(2..=4).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!(
                "\"({})\" is no identifier of GS1, which has 2 to 4 digits",
                id.chars().take(20).collect::<String>()
            ));
        }
        let two = &id[..2];
        if let Some(len) = identifier_digits(two)
            && id.len() != len
        {
            return Err(format!(
                "\"({id})\" is no identifier of GS1: those that begin with {two} have {len} digits"
            ));
        }
        // A bracket may stand in a text; then no identifier follows it.
        let end = after
            .match_indices('(')
            .map(|(i, _)| i)
            .find(|i| {
                after[i + 1..].split_once(')').is_some_and(|(id, _)| {
                    (2..=4).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .unwrap_or(after.len());
        let (text, next) = after.split_at(end);
        rest = next;
        let digits = text.bytes().all(|b| b.is_ascii_digit());
        // How long the parts are that need no end.
        let fixed = match two {
            "00" => Some(18),
            "01" | "02" | "03" => Some(14),
            "04" => Some(16),
            "11" | "12" | "13" | "14" | "15" | "16" | "17" | "18" | "19" | "31" | "32" | "33"
            | "34" | "35" | "36" => Some(6),
            "20" => Some(2),
            "41" => Some(13),
            _ => None,
        };
        let wrong = match fixed {
            Some(len) if !digits || text.len() != len => Some(format!("has {len} digits")),
            None if text.is_empty() || text.len() > 90 => Some("has 1 to 90 characters".into()),
            _ if !text
                .bytes()
                .all(|b| in_gs1(b) || (b == b'#' && id == "8010")) =>
            {
                Some(
                    "has letters, digits and simple signs (!\"%&'()*+,-./:;<=>?_) without spaces"
                        .into(),
                )
            }
            _ if matches!(two, "11" | "12" | "13" | "15" | "16" | "17") && !is_date(text) => Some(
                "is a date: two digits each for the year, the month and the day, which may be 00"
                    .into(),
            ),
            _ => None,
        };
        if let Some(wrong) = wrong {
            return Err(format!("the part ({id}) {wrong}"));
        }
        if matches!(two, "00" | "01" | "02" | "03" | "41") {
            let d: Vec<u8> = text.bytes().map(|b| b - b'0').collect();
            let check = check_digit(&d[..d.len() - 1]);
            if d[d.len() - 1] != check {
                return Err(format!(
                    "the check digit of the part ({id}) is wrong: it should end in {check}"
                ));
            }
        }
        if open {
            data.push(PART);
        }
        data.push_str(id);
        data.push_str(text);
        shown.push_str(&format!("({id}){text}"));
        open = fixed.is_none();
    }
    if data.len() > 2000 {
        return Err("a code of GS1 cannot hold so much".into());
    }
    Ok((data, shown))
}

// ---- Code 39 and Interleaved 2 of 5 ----

/// How wide the wide bars are, in modules.
const WIDE: u8 = 3;

fn code39(value: &str) -> Result<Vec<u8>, String> {
    const SIGNS: &[u8] = b"1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ-. *";
    /// Which of five bars are wide, for the place in a row of ten.
    const BARS: [u8; 10] = [
        0b10001, 0b01001, 0b11000, 0b00101, 0b10100, 0b01100, 0b00011, 0b10010, 0b01010, 0b00110,
    ];
    /// Which of four gaps is wide, for each row of ten.
    const GAPS: [u8; 4] = [0b0100, 0b0010, 0b0001, 0b1000];
    if value.is_empty() {
        return Err("a bar code needs a text".into());
    }
    if value.chars().count() > MAX_BARS_TEXT {
        return Err(format!(
            "a bar code holds at most {MAX_BARS_TEXT} characters"
        ));
    }
    let mut out = Vec::new();
    for c in std::iter::once('*')
        .chain(value.chars())
        .chain(std::iter::once('*'))
    {
        let inner = !out.is_empty();
        let sign = |c: char| SIGNS.iter().position(|s| char::from(*s) == c);
        let (bars, gaps) = match (sign(c), c) {
            (None, '$') => (0, 0b1110),
            (None, '/') => (0, 0b1101),
            (None, '+') => (0, 0b1011),
            (None, '%') => (0, 0b0111),
            (Some(i), _) => (BARS[i % 10], GAPS[i / 10]),
            (None, c) => {
                let hint = if c.is_ascii_lowercase() {
                    "; it has no small letters"
                } else {
                    ""
                };
                return Err(format!(
                    "\"{}\" cannot stand in Code 39, which knows A to Z, digits and - . $ / + % with spaces{hint}; \"code128\" knows more",
                    c.escape_debug()
                ));
            }
        };
        if c == '*' && inner && out.len() < value.chars().count() * 10 {
            return Err("a \"*\" cannot stand in Code 39, where it ends the code".into());
        }
        if inner {
            out.push(1);
        }
        for i in 0..5 {
            out.push(if bars >> (4 - i) & 1 == 1 { WIDE } else { 1 });
            if i < 4 {
                out.push(if gaps >> (3 - i) & 1 == 1 { WIDE } else { 1 });
            }
        }
    }
    Ok(out)
}

fn even_digits(value: &str) -> Result<Vec<u8>, String> {
    let digits: Vec<u8> = value
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'-'))
        .collect();
    if digits.is_empty()
        || digits.len() % 2 == 1
        || digits.len() > MAX_BARS_TEXT
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return Err(format!(
            "an \"itf\" code holds an even number of digits, at most {MAX_BARS_TEXT}; a 0 in front makes it even"
        ));
    }
    Ok(digits.iter().map(|d| d - b'0').collect())
}

/// Digits in pairs: the first one in the bars, the second in the gaps.
fn itf(digits: &[u8]) -> Vec<u8> {
    const WIDES: [u8; 10] = [
        0b00110, 0b10001, 0b01001, 0b11000, 0b00101, 0b10100, 0b01100, 0b00011, 0b10010, 0b01010,
    ];
    let mut out = vec![1; 4];
    for pair in digits.as_chunks::<2>().0 {
        for i in (0..5).rev() {
            for d in pair {
                let wide = WIDES[usize::from(*d)] >> i & 1 == 1;
                out.push(if wide { WIDE } else { 1 });
            }
        }
    }
    out.extend([WIDE, 1, 1]);
    out
}

fn ean<const N: usize>(digits: &[u8; N]) -> Vec<u8> {
    /// Widths of gap, bar, gap, bar.
    const DIGITS: [[u8; 4]; 10] = [
        [3, 2, 1, 1],
        [2, 2, 2, 1],
        [2, 1, 2, 2],
        [1, 4, 1, 1],
        [1, 1, 3, 2],
        [1, 2, 3, 1],
        [1, 1, 1, 4],
        [1, 3, 1, 2],
        [1, 2, 1, 3],
        [3, 1, 1, 2],
    ];
    /// Which digits of the left half are mirrored, by the first digit.
    const FIRST: [u8; 10] = [
        0b000000, 0b001011, 0b001101, 0b001110, 0b010011, 0b011001, 0b011100, 0b010101, 0b010110,
        0b011010,
    ];
    // The first digit of a long number is not drawn, but shown by the others.
    let (mirrored, drawn) = if N == 13 {
        (FIRST[usize::from(digits[0])], &digits[1..])
    } else {
        (0, &digits[..])
    };
    let half = drawn.len() / 2;
    let mut out = vec![1, 1, 1];
    for (i, d) in drawn.iter().enumerate() {
        let mut widths = DIGITS[usize::from(*d)];
        if i < half && mirrored >> (half - 1 - i) & 1 == 1 {
            widths.reverse();
        }
        if i == half {
            out.extend([1, 1, 1, 1, 1]);
        }
        out.extend(widths);
    }
    out.extend([1, 1, 1]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_of_code_128_is_sound() {
        let mut seen = std::collections::HashSet::new();
        for (i, w) in CODE128.iter().enumerate() {
            assert_eq!(w.iter().sum::<u8>(), 11, "{i}");
            assert_eq!((w[0] + w[2] + w[4]) % 2, 0, "{i}");
            assert!(seen.insert(w), "{i}");
        }
    }

    #[test]
    fn check_digits() {
        assert_eq!(
            digits_with_check::<13>("EAN-13", "400638133393").map(|d| d[12]),
            Ok(1)
        );
        assert_eq!(
            digits_with_check::<13>("EAN-13", "4006381333931").map(|d| d[12]),
            Ok(1)
        );
        assert_eq!(
            digits_with_check::<8>("EAN-8", "7351353").map(|d| d[7]),
            Ok(7)
        );
        assert!(digits_with_check::<13>("EAN-13", "4006381333932").is_err());
        assert!(digits_with_check::<13>("EAN-13", "40063813339").is_err());
        assert!(digits_with_check::<8>("EAN-8", "7351353x").is_err());
        for (value, kind, width) in [
            ("4006381333931", Kind::Ean13, 95),
            ("73513537", Kind::Ean8, 67),
        ] {
            assert_eq!(
                Symbol::new(kind, Level::Low, value).map(|s| s.width),
                Ok(width)
            );
        }
    }

    #[test]
    fn code_128_packs_digits() {
        // Start, five pairs, check, and the end with 13 modules.
        let s = Symbol::new(Kind::Code128, Level::Low, "0123456789").expect("code");
        assert_eq!(s.width, 11 * 7 + 13);
        for text in ["1", "12", "123", "12345", "A1234567B", "A12345", "~ a"] {
            let s = Symbol::new(Kind::Code128, Level::Low, text).expect(text);
            assert_eq!((s.width - 13) % 11, 0, "{text}");
        }
        for bad in ["", "ä", "a\n", &"x".repeat(81)] {
            assert!(Symbol::new(Kind::Code128, Level::Low, bad).is_err());
        }
    }

    /// Reed-Solomon against the worked example of the standard: "01234567"
    /// as 1-M.
    #[test]
    fn check_bytes() {
        let data = [
            0x10, 0x20, 0x0c, 0x56, 0x61, 0x80, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11,
            0xec, 0x11,
        ];
        assert_eq!(
            checks(&data, 10),
            [0xa5, 0x24, 0xd4, 0xc1, 0xed, 0x36, 0xc7, 0x87, 0x2c, 0x55]
        );
    }

    #[test]
    fn qr_sizes_and_limits() {
        let size = |text: &str, level| Symbol::new(Kind::Qr, level, text).map(|s| s.width);
        assert_eq!(size("01234567", Level::Medium), Ok(21));
        for (level, most) in LEVELS.into_iter().zip([2953, 2331, 1663, 1273]) {
            assert_eq!(size(&"x".repeat(most), level), Ok(177));
            let err = size(&"x".repeat(most + 1), level).expect_err("too long");
            assert!(err.contains(&most.to_string()), "{err}");
        }
        assert_eq!(size(&"7".repeat(7089), Level::Low), Ok(177));
        assert_eq!(size(&"A".repeat(4296), Level::Low), Ok(177));
        assert!(size("", Level::Low).is_err());
    }

    /// The area inside the outlines is exactly the dark modules.
    #[test]
    fn outlines_hold_the_dark_modules() {
        for text in ["a", "https://example.org/a/long/address?with=parts", "9999"] {
            let m = qr(text, Level::Low).expect("code");
            let loops = outline(&m);
            for y in 0..m.size {
                for x in 0..m.size {
                    // Counts the upright edges to the left of the middle.
                    let mut turns = 0i32;
                    for l in &loops {
                        for (a, b) in l.iter().zip(l.iter().cycle().skip(1)) {
                            let (ya, yb) = (usize::from(a.1), usize::from(b.1));
                            if a.0 == b.0 && usize::from(a.0) <= x {
                                if ya <= y && y < yb {
                                    turns += 1;
                                } else if yb <= y && y < ya {
                                    turns -= 1;
                                }
                            }
                        }
                    }
                    assert_eq!(turns != 0, m.get(x, y), "{text} at {x},{y}");
                }
            }
        }
    }

    /// A number that changes with every module.
    fn print_of(kind: Kind, text: &str) -> (usize, usize, u64) {
        let s = Symbol::new(kind, Level::Medium, text).expect("code");
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for (x, y) in s.loops.iter().flatten() {
            hash = (hash ^ u64::from(*x) << 16 ^ u64::from(*y)).wrapping_mul(0x100_0000_01b3);
        }
        for (a, b) in &s.bars {
            hash = (hash ^ (*a as u64) << 16 ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
        (s.width, s.height.unwrap_or(0), hash)
    }

    /// Codes like these, in all sizes, were read back by a scanner that has
    /// nothing to do with Medu. They have to stay as they were.
    #[test]
    fn codes_stay_as_a_scanner_read_them() {
        let long = "Zeile 12, Grüße! ".repeat(40);
        let found: Vec<_> = [
            (Kind::DataMatrix, "Hallo Welt 123456"),
            (Kind::DataMatrix, &long),
            (Kind::DataMatrix, "привет"),
            (Kind::Gs1DataMatrix, "(01)04012345678901(10)AB1(17)271231"),
            (Kind::Aztec, "Hallo Welt 123456, aber auch: Zeichen!"),
            (Kind::Aztec, &long),
            (Kind::Aztec, "привет"),
            (Kind::Pdf417, "Hallo Welt 123456, Zeichen! 1234567890123456"),
            (Kind::Pdf417, &long[..600]),
            (Kind::Pdf417, "привет"),
            (Kind::Code39, "HALLO-39 $/+%"),
            (Kind::Itf, "12345678"),
            (Kind::Itf14, "1540014128876"),
            (Kind::UpcA, "03600029145"),
            (Kind::Gs1128, "(01)04012345678901(10)AB1(17)271231"),
            (Kind::WideDataMatrix, "SN 2026"),
            (Kind::WideDataMatrix, &long[..40]),
            (Kind::WideGs1DataMatrix, "(01)04012345678901(17)271231"),
        ]
        .into_iter()
        .map(|(kind, text)| print_of(kind, text))
        .collect();
        let known: &[(usize, usize, u64)] = &[
            (18, 18, 16804637344874270771),
            (96, 96, 15368742679929966889),
            (18, 18, 7720112503060232463),
            (18, 18, 6537340701505539597),
            (23, 23, 10219513848553867617),
            (87, 87, 13414812782645872695),
            (19, 19, 913603494311473609),
            (120, 33, 18068258546272700793),
            (324, 108, 8223730105236440819),
            (103, 33, 10604558656236256307),
            (239, 0, 13700809376128498662),
            (81, 0, 17299668683747163719),
            (135, 0, 12359433870404715256),
            (95, 0, 648682172355087787),
            (255, 0, 13120283609431622936),
            (18, 8, 5175197587408588509),
            (48, 16, 14358898887002410709),
            (26, 12, 377129920738211795),
        ];
        assert_eq!(found, known);
    }

    #[test]
    fn parts_of_gs1() {
        let (data, shown) = gs1("(10)A(1)B(17)271231(21)9").expect("parts");
        assert_eq!(data, "10A(1)B\u{1d}17271231219");
        assert_eq!(shown, "(10)A(1)B(17)271231(21)9");
        for (bad, says) in [
            ("", "identifier"),
            ("0104012345678901", "identifier"),
            ("(1)23", "2 to 4 digits"),
            ("(01)04012345678902", "should end in 1"),
            ("(01)123", "14 digits"),
            ("(17)27123", "6 digits"),
            ("(10)", "1 to 90"),
            ("(10)a b", "without spaces"),
            ("(10)ä", "simple signs"),
        ] {
            let err = gs1(bad).expect_err(bad);
            assert!(err.contains(says), "{bad}: {err}");
        }
    }

    #[test]
    fn what_codes_cannot_hold() {
        let err =
            |kind, text: &str| Symbol::new(kind, Level::High, text).expect_err("too much or wrong");
        for kind in [
            Kind::Code39,
            Kind::Itf,
            Kind::DataMatrix,
            Kind::Aztec,
            Kind::Pdf417,
        ] {
            err(kind, "");
            err(kind, &"1".repeat(6001));
        }
        assert!(err(Kind::Code39, "abc").contains("small letters"));
        err(Kind::Code39, "A*B");
        err(Kind::Code39, "*");
        err(Kind::Itf, "123");
        err(Kind::Itf, "12a4");
        err(Kind::UpcA, "036000291453");
        err(Kind::Itf14, "15400141288764");
        for n in 1..400 {
            let text: String = (0..n)
                .map(|i| char::from(b' ' + (i * 7 % 95) as u8))
                .collect();
            for kind in [Kind::DataMatrix, Kind::Aztec, Kind::Pdf417] {
                Symbol::new(kind, Level::Low, &text).expect("code");
            }
        }
    }

    #[test]
    fn gs1_is_strict_about_form() {
        let bad = |v: &str, why: &str| {
            let e = gs1(v).expect_err(v);
            assert!(e.contains(why), "{v}: {e}");
        };
        bad("(310)123456(10)A", "have 4 digits");
        bad("(111)123456", "have 2 digits");
        bad("(41)4012345678901", "have 3 digits");
        bad("(10)A#", "simple signs");
        bad("(10)A[", "simple signs");
        bad("(17)999999", "is a date");
        assert!(gs1("(17)270200").is_ok());
        assert!(gs1("(8010)A#1").is_ok());
        assert!(gs1("(3103)001500(10)A").is_ok());
        let long = format!("(99){}", "a".repeat(47));
        let e = Symbol::new(Kind::Gs1128, Level::Low, &long).expect_err("too long");
        assert!(e.contains("48"), "{e}");
        assert!(Symbol::new(Kind::Gs1DataMatrix, Level::Low, &long).is_ok());
        // This once took an hour.
        assert!(gs1(&format!("(10){}", "(".repeat(16_000_000))).is_err());
    }

    #[test]
    fn check_digits_are_in_the_words() {
        let s = Symbol::new(Kind::Ean13, Level::Low, "400638133393").expect("ean");
        assert_eq!(s.words, "EAN-13: 4006381333931");
        assert_eq!(s.overhang(), (8, 0, 0));
        let s = Symbol::new(Kind::UpcA, Level::Low, "03600029145").expect("upc");
        assert_eq!(s.overhang(), (9, 9, 0));
    }

    #[test]
    fn separators_are_text_outside_gs1() {
        let plain = data_matrix::data_matrix("\u{1d}01", false, false).expect("code");
        let marked = data_matrix::data_matrix("01", true, false).expect("code");
        assert_ne!(plain.dark, marked.dark);
    }

    #[test]
    fn a_rectangle_holds_less() {
        let code = |n: usize| Symbol::new(Kind::WideDataMatrix, Level::Low, &"7".repeat(n));
        let size = |n: usize| code(n).map(|s| (s.width, s.height)).expect("fits");
        assert_eq!(size(10), (18, Some(8)));
        assert_eq!(size(20), (32, Some(8)));
        assert_eq!(size(32), (26, Some(12)));
        assert_eq!(size(44), (36, Some(12)));
        assert_eq!(size(64), (36, Some(16)));
        assert_eq!(size(98), (48, Some(16)));
        assert!(code(99).expect_err("too long").contains("a square one"));
    }

    #[test]
    fn pdf417_has_a_lower_level() {
        // One code may be larger by chance, as its rows must be full.
        let size = |l| -> usize {
            (50..350)
                .map(|n| pdf417::pdf417(&"x".repeat(n), l).expect("code").dark.len())
                .sum()
        };
        assert!(size(Level::Low) < size(Level::Medium));
        let e = pdf417::pdf417(&"x".repeat(3000), Level::High)
            .map(|_| ())
            .expect_err("long");
        assert!(!e.contains("lower"), "{e}");
    }
}
