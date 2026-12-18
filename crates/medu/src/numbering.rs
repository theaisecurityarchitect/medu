//! Numbering patterns such as `1.`, `1.1`, `(a)` or `I`.
//!
//! A pattern is made of counting symbols (`1`, `a`, `A`, `i`, `I`, `*`) and
//! any other characters around them. With more numbers than symbols the last
//! symbol is repeated with its prefix, so `1.1` numbers any depth.

/// A counting symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Arabic,
    LowerLatin,
    UpperLatin,
    LowerRoman,
    UpperRoman,
    Symbol,
}

impl Kind {
    fn of(c: char) -> Option<Self> {
        Some(match c {
            '1' => Self::Arabic,
            'a' => Self::LowerLatin,
            'A' => Self::UpperLatin,
            'i' => Self::LowerRoman,
            'I' => Self::UpperRoman,
            '*' => Self::Symbol,
            _ => return None,
        })
    }

    fn apply(self, n: u64, out: &mut String) {
        match self {
            Self::Arabic => out.push_str(&n.to_string()),
            Self::LowerLatin | Self::UpperLatin => {
                if n == 0 {
                    out.push('-');
                    return;
                }
                let base = if self == Self::LowerLatin { b'a' } else { b'A' };
                let mut digits = Vec::new();
                let mut n = n;
                while n > 0 && digits.len() < 16 {
                    n -= 1;
                    digits.push(base + (n % 26) as u8);
                    n /= 26;
                }
                out.extend(digits.iter().rev().map(|b| *b as char));
            }
            Self::LowerRoman | Self::UpperRoman => {
                if n == 0 || n > 3_999_999 {
                    out.push_str(&n.to_string());
                    return;
                }
                const TABLE: &[(u64, &str)] = &[
                    (1000, "M"),
                    (900, "CM"),
                    (500, "D"),
                    (400, "CD"),
                    (100, "C"),
                    (90, "XC"),
                    (50, "L"),
                    (40, "XL"),
                    (10, "X"),
                    (9, "IX"),
                    (5, "V"),
                    (4, "IV"),
                    (1, "I"),
                ];
                let mut n = n;
                let mut s = String::new();
                for (value, name) in TABLE {
                    while n >= *value && s.len() < 64 {
                        s.push_str(name);
                        n -= value;
                    }
                }
                if self == Self::LowerRoman {
                    s = s.to_lowercase();
                }
                out.push_str(&s);
            }
            Self::Symbol => {
                const SYMBOLS: &[char] = &['*', '†', '‡', '§', '¶', '‖'];
                if n == 0 {
                    out.push('-');
                    return;
                }
                let sym = SYMBOLS[((n - 1) % SYMBOLS.len() as u64) as usize];
                let count = ((n - 1) / SYMBOLS.len() as u64 + 1).min(8);
                for _ in 0..count {
                    out.push(sym);
                }
            }
        }
    }
}

/// A parsed numbering pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbering {
    pieces: Vec<(String, Kind)>,
    suffix: String,
}

impl Numbering {
    /// Parses a pattern. `None` if it has no counting symbol.
    pub fn parse(pattern: &str) -> Option<Self> {
        let mut pieces = Vec::new();
        let mut prefix = String::new();
        for c in pattern.chars().take(64) {
            match Kind::of(c) {
                Some(kind) => pieces.push((std::mem::take(&mut prefix), kind)),
                None => prefix.push(c),
            }
        }
        (!pieces.is_empty()).then_some(Self {
            pieces,
            suffix: prefix,
        })
    }

    /// How many counting symbols the pattern has.
    pub fn symbols(&self) -> usize {
        self.pieces.len()
    }

    /// Formats the numbers.
    pub fn apply(&self, numbers: &[u64]) -> String {
        let mut out = String::new();
        let n = self.pieces.len();
        for (i, number) in numbers.iter().enumerate() {
            if let Some((prefix, kind)) = self.pieces.get(i) {
                out.push_str(prefix);
                kind.apply(*number, &mut out);
            } else {
                let (prefix, kind) = &self.pieces[n - 1];
                if prefix.is_empty() {
                    out.push_str(&self.suffix);
                } else {
                    out.push_str(prefix);
                }
                kind.apply(*number, &mut out);
            }
        }
        out.push_str(&self.suffix);
        out
    }

    /// Formats the last number only, as lists do when they do not repeat the
    /// numbers of outer lists.
    pub fn apply_last(&self, numbers: &[u64]) -> String {
        let Some(last) = numbers.last() else {
            return String::new();
        };
        let i = (numbers.len() - 1).min(self.pieces.len() - 1);
        let (prefix, kind) = &self.pieces[i];
        let mut out = String::new();
        // Keep an opening bracket such as "(" but not a separator.
        if i == 0 {
            out.push_str(prefix);
        }
        kind.apply(*last, &mut out);
        out.push_str(&self.suffix);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(p: &str, n: &[u64]) -> String {
        Numbering::parse(p).unwrap().apply(n)
    }

    #[test]
    fn patterns() {
        assert_eq!(fmt("1.", &[3]), "3.");
        assert_eq!(fmt("1.1", &[2, 3]), "2.3");
        assert_eq!(fmt("1.1", &[2, 3, 4]), "2.3.4");
        assert_eq!(fmt("1.", &[1, 2]), "1.2.");
        assert_eq!(fmt("(a)", &[28]), "(ab)");
        assert_eq!(fmt("I", &[1994]), "MCMXCIV");
        assert_eq!(fmt("i)", &[4]), "iv)");
        assert_eq!(fmt("1 / 1", &[3, 10]), "3 / 10");
        assert_eq!(fmt("*", &[2]), "†");
        assert!(Numbering::parse("--").is_none());
    }
}
