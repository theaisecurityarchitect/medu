//! PDF417 (ISO/IEC 15438).

use super::{Bits, Level, Matrix};

/// The bars and gaps of a word by cluster and value, as 15 bits; the module
/// before them is always dark, and the one after them light.
const PATTERNS: &str = include_str!("pdf417.txt");
const WORDS: usize = 929;
/// How many modules high a row is.
const ROW: usize = 3;

const TO_TEXT: u16 = 900;
const TO_BYTES: u16 = 901;
const TO_DIGITS: u16 = 902;
const TO_SIXES: u16 = 924;
const ALPHABET: u16 = 927;

fn pattern(cluster: usize, word: u16) -> usize {
    let n = (cluster * WORDS + usize::from(word)) * 4;
    // 96 signs stand in a line; each cluster begins a new one.
    let line = (WORDS * 4).div_ceil(96);
    let in_cluster = usize::from(word) * 4;
    debug_assert!(n < PATTERNS.len());
    let at = cluster * (WORDS * 4 + line) + in_cluster + in_cluster / 96;
    let bits = PATTERNS
        .get(at..at + 4)
        .and_then(|s| usize::from_str_radix(s, 16).ok())
        .unwrap_or(0);
    1 << 16 | bits << 1
}

/// The tables of letters; a value and a byte at a time.
const CAPITAL: usize = 0;
const SMALL: usize = 1;
const MIXED: usize = 2;
const SIGNS: usize = 3;

fn letter(table: usize, b: u8) -> Option<u16> {
    const MIXED_SIGNS: &[u8] = b"0123456789&\r\t,:#-.$/+%*=^";
    const SIGN: &[u8] = b";<>@[\\]_`~!\r\t,:\n-.$/\"|*()?{}'";
    let at = |list: &[u8]| list.iter().position(|s| *s == b).map(|i| i as u16);
    match (table, b) {
        (CAPITAL | SMALL | MIXED, b' ') => Some(26),
        (CAPITAL, b'A'..=b'Z') => Some(u16::from(b - b'A')),
        (SMALL, b'a'..=b'z') => Some(u16::from(b - b'a')),
        (MIXED, _) => at(MIXED_SIGNS),
        (SIGNS, _) => at(SIGN),
        _ => None,
    }
}

fn is_text(b: u8) -> bool {
    (CAPITAL..=SIGNS).any(|t| letter(t, b).is_some())
}

/// Two letters in a word.
fn text(bytes: &[u8], out: &mut Vec<u16>) {
    let mut values: Vec<u16> = Vec::with_capacity(bytes.len() * 2);
    let mut table = CAPITAL;
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(v) = letter(table, b) {
            values.push(v);
            continue;
        }
        let next = bytes.get(i + 1).copied();
        let goes_on = |t: usize| next.is_some_and(|n| letter(t, n).is_some());
        // A single capital among small letters, and a single sign.
        if table == SMALL && b.is_ascii_uppercase() && !goes_on(CAPITAL) {
            values.extend([27, u16::from(b - b'A')]);
            continue;
        }
        if table != SIGNS
            && letter(MIXED, b).is_none()
            && let Some(v) = letter(SIGNS, b)
        {
            values.extend([29, v]);
            continue;
        }
        let to = (CAPITAL..=SIGNS)
            .find(|t| letter(*t, b).is_some())
            .unwrap_or(CAPITAL);
        let way: &[u16] = match (table, to) {
            (CAPITAL, SMALL) | (MIXED, SMALL) => &[27],
            (CAPITAL | SMALL, MIXED) => &[28],
            (SMALL, CAPITAL) => &[28, 28],
            (MIXED, CAPITAL) | (SIGNS, CAPITAL) => &[if table == MIXED { 28 } else { 29 }],
            (SIGNS, SMALL) => &[29, 27],
            (SIGNS, MIXED) => &[29, 28],
            _ => &[],
        };
        values.extend(way);
        table = to;
        values.extend(letter(table, b));
    }
    if values.len() % 2 == 1 {
        values.push(29);
    }
    out.extend(values.as_chunks::<2>().0.iter().map(|v| v[0] * 30 + v[1]));
}

/// Forty-four digits in fifteen words.
fn digits(bytes: &[u8], out: &mut Vec<u16>) {
    for part in bytes.chunks(44) {
        // The digits with a one before them, as a number to the base 900.
        let mut number: Vec<u32> = vec![1];
        for d in part {
            let mut carry = u32::from(d - b'0');
            for n in &mut number {
                let v = *n * 10 + carry;
                *n = v % 900;
                carry = v / 900;
            }
            if carry > 0 {
                number.push(carry);
            }
        }
        out.extend(number.iter().rev().map(|n| *n as u16));
    }
}

fn bytes(bytes: &[u8], out: &mut Vec<u16>) {
    let (sixes, rest) = bytes.as_chunks::<6>();
    for six in sixes {
        let mut n = six.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        let mut words = [0u16; 5];
        for w in words.iter_mut().rev() {
            *w = (n % 900) as u16;
            n /= 900;
        }
        out.extend(words);
    }
    out.extend(rest.iter().map(|b| u16::from(*b)));
}

/// The words for a text, without their count.
fn words(value: &str) -> Vec<u16> {
    let mut out = Vec::new();
    // Without a word about it, readers take the bytes for Latin letters.
    let latin: Option<Vec<u8>> = value
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect();
    let data = latin.unwrap_or_else(|| {
        out.extend([ALPHABET, 26]);
        value.as_bytes().to_vec()
    });
    let run =
        |at: usize, like: &dyn Fn(u8) -> bool| data[at..].iter().take_while(|b| like(**b)).count();
    let many_digits = |at: usize| run(at, &|b| b.is_ascii_digit()) >= 13;
    let mut at = 0;
    // A code begins with letters.
    let mut in_text = true;
    while at < data.len() {
        if many_digits(at) {
            let count = run(at, &|b| b.is_ascii_digit());
            out.push(TO_DIGITS);
            digits(&data[at..at + count], &mut out);
            at += count;
            in_text = false;
            continue;
        }
        let start = at;
        while at < data.len() && is_text(data[at]) && !many_digits(at) {
            at += 1;
        }
        if at - start >= 5 || (at == data.len() && at > start) {
            if !in_text {
                out.push(TO_TEXT);
            }
            text(&data[start..at], &mut out);
            in_text = true;
            continue;
        }
        at = start;
        let mut letters = 0;
        while at < data.len() && !many_digits(at) && letters < 5 {
            letters = if is_text(data[at]) { letters + 1 } else { 0 };
            at += 1;
        }
        if letters == 5 {
            at -= 5;
        }
        let part = &data[start..at];
        out.push(if part.len().is_multiple_of(6) {
            TO_SIXES
        } else {
            TO_BYTES
        });
        bytes(part, &mut out);
        in_text = false;
    }
    out
}

/// The check words, counted modulo 929.
fn checks(data: &[u16], count: usize) -> Vec<u16> {
    const M: u32 = 929;
    let mut divisor = vec![0u32; count];
    divisor[count - 1] = 1;
    let mut root = 1;
    for _ in 0..count {
        root = root * 3 % M;
        // Times (x - root); the highest power is left out.
        for i in 0..count {
            let next = divisor.get(i + 1).copied().unwrap_or(0);
            divisor[i] = (divisor[i] * (M - root) + next) % M;
        }
    }
    let mut rest = vec![0u32; count];
    for d in data {
        let factor = (u32::from(*d) + rest[0]) % M;
        rest.rotate_left(1);
        rest[count - 1] = 0;
        for (r, d) in rest.iter_mut().zip(&divisor) {
            *r = (*r + (M - factor) * d) % M;
        }
    }
    rest.into_iter().map(|r| ((M - r) % M) as u16).collect()
}

pub fn pdf417(value: &str, level: Level) -> Result<Matrix, String> {
    if value.is_empty() {
        return Err("a PDF417 code needs a text".into());
    }
    let long = "the text is too long for a PDF417 code";
    if value.len() > 4000 {
        return Err(long.into());
    }
    let words = words(value);
    let usual = match words.len() {
        0..=40 => 2,
        41..=160 => 3,
        161..=320 => 4,
        _ => 5,
    };
    let level = match level {
        Level::Low => usual - 1,
        Level::Medium => usual,
        Level::Quartile => usual + 1,
        Level::High => usual + 2,
    };
    let check = 2usize << level;
    let all = words.len() + 1 + check;
    // About three times as wide as high.
    let Some((columns, rows)) = (1..=30usize)
        .map(|c| (c, all.div_ceil(c).max(3)))
        .filter(|(c, r)| *r <= 90 && c * r <= 928)
        .min_by_key(|(c, r)| (17 * c + 69).abs_diff(3 * ROW * r))
    else {
        // The lowest level has 32 words of checks here.
        let help = if words.len() + 1 + 32 <= 928 {
            "; a lower \"level\" helps"
        } else {
            ""
        };
        return Err(format!("{long}: it needs {all} words of at most 928{help}"));
    };
    let count = columns * rows - check;
    let mut data = Vec::with_capacity(columns * rows);
    data.push(count as u16);
    data.extend(&words);
    data.resize(count, TO_TEXT);
    data.extend(checks(&data, check));
    let width = 17 * columns + 69;
    let mut m = Matrix::new(width, rows * ROW);
    for (r, row) in data.chunks_exact(columns).enumerate() {
        let cluster = r % 3;
        let about = [(rows - 1) / 3, level * 3 + (rows - 1) % 3, columns - 1];
        let beside = |i: usize| (30 * (r / 3) + about[i % 3]) as u16;
        let mut bits = Bits(Vec::with_capacity(width));
        bits.push(0x1fea8, 17);
        bits.push(pattern(cluster, beside(cluster)), 17);
        for w in row {
            bits.push(pattern(cluster, *w), 17);
        }
        bits.push(pattern(cluster, beside(cluster + 2)), 17);
        bits.push(0x3fa29, 18);
        for line in 0..ROW {
            let at = (r * ROW + line) * width;
            m.dark[at..at + width].copy_from_slice(&bits.0);
        }
    }
    Ok(m)
}
