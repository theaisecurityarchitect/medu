//! Aztec codes (ISO/IEC 24778).

use super::field::Field;
use super::{Bits, Level, Matrix};

/// The tables that characters are taken from.
const UPPER: usize = 0;
const LOWER: usize = 1;
const MIXED: usize = 2;
const DIGIT: usize = 3;
const PUNCT: usize = 4;

/// How one gets from a table to another for good: from, to, the word.
const LATCHES: [(usize, usize, u16); 10] = [
    (UPPER, LOWER, 28),
    (UPPER, MIXED, 29),
    (UPPER, DIGIT, 30),
    (LOWER, MIXED, 29),
    (LOWER, DIGIT, 30),
    (MIXED, LOWER, 28),
    (MIXED, UPPER, 29),
    (MIXED, PUNCT, 30),
    (DIGIT, UPPER, 14),
    (PUNCT, UPPER, 31),
];

/// How many bits a word of a table has.
fn bits_of(table: usize) -> usize {
    if table == DIGIT { 4 } else { 5 }
}

/// The word for a byte in a table.
fn word(table: usize, b: u8) -> Option<u16> {
    const MARKS: &[u8] = b"!\"#$%&'()*+,-./:;<=>?[]{}";
    const OTHER: &[u8] = b"@\\^_`|~\x7f";
    let at = |list: &[u8], first: u16| list.iter().position(|m| *m == b).map(|i| first + i as u16);
    match (table, b) {
        (UPPER | LOWER | MIXED | DIGIT, b' ') => Some(1),
        (UPPER, b'A'..=b'Z') => Some(u16::from(b - b'A') + 2),
        (LOWER, b'a'..=b'z') => Some(u16::from(b - b'a') + 2),
        (MIXED, 1..=13) => Some(u16::from(b) + 1),
        (MIXED, 27..=31) => Some(u16::from(b) - 12),
        (MIXED, _) => at(OTHER, 20),
        (DIGIT, b'0'..=b'9') => Some(u16::from(b - b'0') + 2),
        (DIGIT, b',') => Some(12),
        (DIGIT, b'.') => Some(13),
        (PUNCT, b'\r') => Some(1),
        (PUNCT, _) => at(MARKS, 6),
        _ => None,
    }
}

/// How a place in the text was reached.
#[derive(Clone, Copy)]
enum Step {
    Start,
    /// The table changed.
    Latch(usize, u16),
    /// One character from the table in force, or, for this once, from another.
    Char(usize, usize),
    /// Two characters that have one word together.
    Pair(usize, u16),
    /// Bytes as they are, since this place.
    Bytes(usize),
}

const FAR: usize = usize::MAX / 2;

/// The cheapest way to each place in the text with each table in force.
struct Ways {
    cost: Vec<[usize; 5]>,
    how: Vec<[Step; 5]>,
}

impl Ways {
    fn offer(&mut self, at: usize, table: usize, cost: usize, step: Step) {
        if cost < self.cost[at][table] {
            self.cost[at][table] = cost;
            self.how[at][table] = step;
        }
    }
}

/// The bits to say that a table is used for one character only.
fn shift(from: usize, to: usize) -> Option<u16> {
    match (from, to) {
        (UPPER | LOWER | MIXED | DIGIT, PUNCT) => Some(0),
        (LOWER, UPPER) => Some(28),
        (DIGIT, UPPER) => Some(15),
        _ => None,
    }
}

/// The bits for some bytes: the shortest way through the tables.
fn pack(text: &[u8], out: &mut Bits) {
    let n = text.len();
    let mut ways = Ways {
        cost: vec![[FAR; 5]; n + 1],
        how: vec![[Step::Start; 5]; n + 1],
    };
    ways.cost[0][UPPER] = 0;
    // For long runs of bytes: where they best begin, by what that costs less
    // the bytes before.
    let mut runs: [Option<(isize, usize)>; 3] = [None; 3];
    for i in 0..=n {
        if let Some(from) = i.checked_sub(32) {
            for (table, best) in runs.iter_mut().enumerate() {
                let cost = ways.cost[from][table];
                let worth = cost as isize - 8 * from as isize;
                if cost < FAR && best.is_none_or(|(w, _)| worth < w) {
                    *best = Some((worth, from));
                }
                if let Some((worth, from)) = *best
                    && i - from <= 2047 + 31
                {
                    let cost = worth + 8 * i as isize + 21;
                    ways.offer(i, table, cost as usize, Step::Bytes(from));
                }
            }
        }
        // One may need several changes to get to a table.
        for _ in 0..4 {
            for (from, to, word) in LATCHES {
                let cost = ways.cost[i][from] + bits_of(from);
                ways.offer(i, to, cost, Step::Latch(from, word));
            }
        }
        let Some(&b) = text.get(i) else {
            break;
        };
        let pair = match text.get(i..i + 2) {
            Some(b"\r\n") => Some(2),
            Some(b". ") => Some(3),
            Some(b", ") => Some(4),
            Some(b": ") => Some(5),
            _ => None,
        };
        for table in 0..5 {
            let cost = ways.cost[i][table];
            if cost >= FAR {
                continue;
            }
            if word(table, b).is_some() {
                let cost = cost + bits_of(table);
                ways.offer(i + 1, table, cost, Step::Char(table, table));
            }
            for other in [UPPER, PUNCT] {
                let shifted = cost + bits_of(table) + 5;
                if shift(table, other).is_some() {
                    if word(other, b).is_some() {
                        ways.offer(i + 1, table, shifted, Step::Char(table, other));
                    }
                    if other == PUNCT
                        && let Some(pair) = pair
                    {
                        ways.offer(i + 2, table, shifted, Step::Pair(table, pair));
                    }
                }
            }
            if table == PUNCT
                && let Some(pair) = pair
            {
                ways.offer(i + 2, table, cost + 5, Step::Pair(table, pair));
            }
            if table <= MIXED {
                for len in 1..=31.min(n - i) {
                    ways.offer(i + len, table, cost + 10 + 8 * len, Step::Bytes(i));
                }
            }
        }
    }
    // Back from the cheapest end.
    let mut at = n;
    let mut table = (0..5).min_by_key(|t| ways.cost[n][*t]).unwrap_or(UPPER);
    let mut path = Vec::new();
    loop {
        let step = ways.how[at][table];
        path.push((step, at, table));
        match step {
            Step::Start => break,
            Step::Latch(from, _) => table = from,
            Step::Char(from, _) => (at, table) = (at - 1, from),
            Step::Pair(from, _) => (at, table) = (at - 2, from),
            Step::Bytes(from) => at = from,
        }
    }
    for (step, at, table) in path.into_iter().rev() {
        match step {
            Step::Start => {}
            Step::Latch(from, word) => out.push(usize::from(word), bits_of(from)),
            Step::Char(from, used) => {
                if let Some(s) = shift(from, used).filter(|_| from != used) {
                    out.push(usize::from(s), bits_of(from));
                }
                let w = word(used, text[at - 1]).unwrap_or(0);
                out.push(usize::from(w), bits_of(used));
            }
            Step::Pair(from, word) => {
                if from != PUNCT {
                    out.push(0, bits_of(from));
                }
                out.push(usize::from(word), 5);
            }
            Step::Bytes(from) => {
                debug_assert!(table <= MIXED);
                out.push(31, 5);
                let len = at - from;
                if len <= 31 {
                    out.push(len, 5);
                } else {
                    out.push(0, 5);
                    out.push(len - 31, 11);
                }
                for b in &text[from..at] {
                    out.push(usize::from(*b), 8);
                }
            }
        }
    }
}

/// Cuts bits into words, none of which may be all dark or all light.
fn stuffed(bits: &[bool], size: usize) -> Vec<u16> {
    let mask = (1u16 << size) - 2;
    let mut out = Vec::with_capacity(bits.len() / size + 1);
    let mut i = 0;
    while i < bits.len() {
        let mut word = 0;
        for j in 0..size {
            word = word << 1 | u16::from(bits.get(i + j).copied().unwrap_or(true));
        }
        if word & mask == mask || word & mask == 0 {
            out.push(if word & mask == 0 { 1 } else { mask });
            i += size - 1;
        } else {
            out.push(word);
            i += size;
        }
    }
    out
}

fn field(word: usize) -> Field {
    match word {
        4 => Field::new(16, 0x13),
        6 => Field::new(64, 0x43),
        8 => Field::new(256, 0x12d),
        10 => Field::new(1024, 0x409),
        _ => Field::new(4096, 0x1069),
    }
}

/// Words with their checks, as bits that fill a given room.
fn with_checks(words: &[u16], size: usize, room: usize) -> Vec<bool> {
    let count = room / size - words.len();
    let checks = field(size).checks(words.iter().copied(), count);
    let mut out = Bits(Vec::with_capacity(room));
    out.push(0, room % size);
    for w in words.iter().chain(&checks) {
        out.push(usize::from(*w), size);
    }
    out.0
}

pub fn aztec(value: &str, level: Level) -> Result<Matrix, String> {
    if value.is_empty() {
        return Err("an Aztec code needs a text".into());
    }
    let long = || -> String { "the text is too long for an Aztec code".into() };
    if value.len() > 4000 {
        return Err(long());
    }
    let mut bits = Bits(Vec::new());
    // Without a word about it, readers take the bytes for Latin letters.
    let latin: Option<Vec<u8>> = value
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect();
    match latin {
        Some(text) => pack(&text, &mut bits),
        None => {
            // A shift to the signs, the sign for a change of alphabet, and
            // "26", which is UTF-8, in digits.
            for (word, size) in [(0, 5), (0, 5), (2, 3), (4, 4), (8, 4)] {
                bits.push(word, size);
            }
            pack(value.as_bytes(), &mut bits);
        }
    }
    let share = match level {
        Level::Low => 10,
        Level::Medium => 23,
        Level::Quartile => 36,
        Level::High => 50,
    };
    // The share is that of the whole code.
    let least = bits.0.len() * share / (100 - share) + 11;
    let mut found = None;
    for i in 0..=32usize {
        let compact = i <= 3;
        let layers = if compact { i + 1 } else { i };
        let room = (if compact { 88 } else { 112 } + 16 * layers) * layers;
        let size = match layers {
            0..=2 => 6,
            3..=8 => 8,
            9..=22 => 10,
            _ => 12,
        };
        let words = stuffed(&bits.0, size);
        let most = if compact { 64 } else { 2048 };
        if words.len() <= most && words.len() * size + least <= room - room % size {
            found = Some((compact, layers, room, size, words));
            break;
        }
    }
    let (compact, layers, room, size, words) = found.ok_or_else(long)?;
    let count = words.len();
    let data = with_checks(&words, size, room);
    let mut about = Bits(Vec::new());
    let (about_size, about_room) = if compact { (6, 28) } else { (11, 40) };
    about.push(layers - 1, if compact { 2 } else { 5 });
    about.push(count - 1, about_size);
    let nibbles: Vec<u16> = about
        .0
        .chunks(4)
        .map(|c| c.iter().fold(0, |n, b| n << 1 | u16::from(*b)))
        .collect();
    let about = with_checks(&nibbles, 4, about_room);
    Ok(draw(compact, layers, &data, &about))
}

/// Puts the bits around the middle.
fn draw(compact: bool, layers: usize, data: &[bool], about: &[bool]) -> Matrix {
    let inner = if compact { 11 } else { 14 } + layers * 4;
    let half = inner / 2;
    let side = if compact {
        inner
    } else {
        inner + 1 + 2 * ((half - 1) / 15)
    };
    let middle = side / 2;
    // Lines of reference run through the larger codes; the data jumps them.
    let map: Vec<usize> = if compact {
        (0..inner).collect()
    } else {
        let mut map = vec![0; inner];
        for i in 0..half {
            let off = i + i / 15;
            map[half - i - 1] = middle - off - 1;
            map[half + i] = middle + off + 1;
        }
        map
    };
    let mut m = Matrix::new(side, side);
    let mut set = |x: usize, y: usize| m.dark[y * side + x] = true;
    let mut bits = data.iter().copied();
    for i in 0..layers {
        let row = (layers - i) * 4 + if compact { 9 } else { 12 };
        let (near, far) = (i * 2, inner - 1 - i * 2);
        for edge in 0..4 {
            for j in 0..row {
                for k in 0..2 {
                    if bits.next() == Some(true) {
                        let (x, y) = match edge {
                            0 => (near + k, near + j),
                            1 => (near + j, far - k),
                            2 => (far - k, far - j),
                            _ => (far - j, near + k),
                        };
                        set(map[x], map[y]);
                    }
                }
            }
        }
    }
    // The size, around the eye.
    let (length, off) = if compact { (7, 5) } else { (10, 7) };
    for i in 0..length {
        let at = if compact {
            middle - 3 + i
        } else {
            middle - 5 + i + i / 5
        };
        for (bit, x, y) in [
            (i, at, middle - off),
            (length + i, middle + off, at),
            (3 * length - 1 - i, at, middle + off),
            (4 * length - 1 - i, middle - off, at),
        ] {
            if about[bit] {
                set(x, y);
            }
        }
    }
    // The eye: squares in one another, and corners that show the way up.
    let eye = if compact { 5 } else { 7 };
    for i in (0..eye).step_by(2) {
        for j in middle - i..=middle + i {
            set(j, middle - i);
            set(j, middle + i);
            set(middle - i, j);
            set(middle + i, j);
        }
    }
    let (low, high) = (middle - eye, middle + eye);
    for (x, y) in [
        (low, low),
        (low + 1, low),
        (low, low + 1),
        (high, low),
        (high, low + 1),
        (high, high - 1),
    ] {
        set(x, y);
    }
    if !compact {
        for step in 0..half.div_ceil(15) {
            let j = step * 16;
            if step * 15 >= half - 1 {
                break;
            }
            for k in (middle % 2..side).step_by(2) {
                set(middle - j, k);
                set(middle + j, k);
                set(k, middle - j);
                set(k, middle + j);
            }
        }
    }
    m
}
