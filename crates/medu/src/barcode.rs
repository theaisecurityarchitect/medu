//! QR codes and bar codes, from the text to the outline of the dark parts.
//!
//! The tables and rules are those of ISO/IEC 18004 (QR), 15417 (Code 128) and
//! 15420 (EAN).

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
}

/// How much of a QR code may be lost: about 7, 15, 25 or 30 percent.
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
    loops: Vec<Vec<(u8, u8)>>,
    bars: Vec<(usize, usize)>,
}

impl Symbol {
    /// Makes the code for a text.
    pub fn new(kind: Kind, level: Level, value: &str) -> Result<Self, String> {
        let (name, mut symbol) = match kind {
            Kind::Qr => ("QR code", Self::of_matrix(&qr(value, level)?)),
            Kind::Code128 => ("Code 128", Self::of_bars(&code128(value)?, (10, 10))),
            Kind::Ean13 => ("EAN-13", Self::of_bars(&ean::<13>(value)?, (11, 7))),
            Kind::Ean8 => ("EAN-8", Self::of_bars(&ean::<8>(value)?, (7, 7))),
        };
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

    fn of_matrix(m: &Matrix) -> Self {
        Self {
            width: m.size,
            height: Some(m.size),
            quiet: (4, 4, 4),
            words: String::new(),
            loops: outline(m),
            bars: Vec::new(),
        }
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
        }
    }

    /// The outline for a module of the given size, with its top-left corner
    /// at `at`. `height` is the length of bars.
    pub fn path(&self, at: Point, module: f64, height: f64) -> Vec<PathItem> {
        let mut out = Vec::new();
        for l in &self.loops {
            out.extend(crate::curve::closed(l.iter().map(|(x, y)| {
                at + Point::new(f64::from(*x) * module, f64::from(*y) * module)
            })));
        }
        for (a, b) in &self.bars {
            let (a, b) = (*a as f64 * module, *b as f64 * module);
            let mut bar = crate::frame::Shape::rect(
                Size::new(b - a, height),
                crate::paint::Paint::Solid(crate::geom::Color::BLACK),
            )
            .path;
            crate::curve::shift(&mut bar, at + Point::new(a, 0.0));
            out.extend(bar);
        }
        out
    }
}

/// Walks around the dark parts, so that no seams show between modules.
fn outline(m: &Matrix) -> Vec<Vec<(u8, u8)>> {
    let n = m.size;
    let dark = |x: usize, y: usize| x < n && y < n && m.get(x, y);
    // The edges leaving each corner, as bits: right, down, left, up. The dark
    // side is always on the right hand.
    let mut edges = vec![0u8; (n + 1) * (n + 1)];
    let at = |x: usize, y: usize| y * (n + 1) + x;
    for y in 0..n {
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
                    .map(|c| ((c % (n + 1)) as u8, (c / (n + 1)) as u8))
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
    size: usize,
    dark: Vec<bool>,
    /// Modules that belong to the frame of the code and not to the data.
    fixed: Vec<bool>,
}

impl Matrix {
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
            && 4 + length_bits(version) + payload <= data_bytes(version, level) * 8
    };
    let Some(version) = (1..=40).find(|v| fits(*v, least)) else {
        let bits = data_bytes(40, least) * 8 - 4 - length_bits(40);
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

fn code128(value: &str) -> Result<Vec<u8>, String> {
    let text = value.as_bytes();
    if text.is_empty() {
        return Err("a bar code needs a text".into());
    }
    if let Some(c) = value.chars().find(|c| !matches!(c, ' '..='~')) {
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
        } else if want != pairs {
            values.push(if want { 99 } else { 100 });
        }
        pairs = want;
        if !pairs {
            values.push(usize::from(text[at] - b' '));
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

/// The number with its check digit.
fn ean_digits<const N: usize>(value: &str) -> Result<[u8; N], String> {
    let given: Vec<u8> = value
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'-'))
        .collect();
    if !given.iter().all(u8::is_ascii_digit) || !(given.len() == N || given.len() == N - 1) {
        return Err(format!(
            "an EAN-{N} has {N} digits, or {} without the check digit",
            N - 1
        ));
    }
    let mut out = [0; N];
    for (o, g) in out.iter_mut().zip(&given) {
        *o = g - b'0';
    }
    let sum: u32 = out[..N - 1]
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| u32::from(*d) * if i % 2 == 0 { 3 } else { 1 })
        .sum();
    let check = ((10 - sum % 10) % 10) as u8;
    if given.len() == N && out[N - 1] != check {
        return Err(format!(
            "the check digit of the EAN-{N} is wrong: it ends in {}, but should end in {check}",
            out[N - 1]
        ));
    }
    out[N - 1] = check;
    Ok(out)
}

fn ean<const N: usize>(value: &str) -> Result<Vec<u8>, String> {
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
    let digits = ean_digits::<N>(value)?;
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
    Ok(out)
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
        assert_eq!(ean_digits::<13>("400638133393").map(|d| d[12]), Ok(1));
        assert_eq!(ean_digits::<13>("4006381333931").map(|d| d[12]), Ok(1));
        assert_eq!(ean_digits::<8>("7351353").map(|d| d[7]), Ok(7));
        assert!(ean_digits::<13>("4006381333932").is_err());
        assert!(ean_digits::<13>("40063813339").is_err());
        assert!(ean_digits::<8>("7351353x").is_err());
        assert_eq!(ean::<13>("4006381333931").map(|w| w.len()), Ok(59));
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
}
