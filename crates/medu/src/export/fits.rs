//! Whether fonts and the programs of gradients in a file that is to be signed
//! can be read in one way only.

use read_fonts::ps::cff::CffFontRef;
use read_fonts::ps::charstring::CommandSink;
use read_fonts::tables::glyf::Glyph;
use read_fonts::types::{Fixed, GlyphId};
use read_fonts::{FontRef, TableProvider};

/// How much may still be done for the fonts of a file.
pub struct Budget {
    /// How many lines and curves may still be drawn.
    strokes: usize,
    /// When to stop.
    until: Option<std::time::Instant>,
}

impl Budget {
    /// Far more than a file of Medu needs.
    pub fn new() -> Self {
        // There is no clock in a browser.
        let now = (!cfg!(target_family = "wasm")).then(std::time::Instant::now);
        Self {
            strokes: 200_000_000,
            until: now.and_then(|now| now.checked_add(std::time::Duration::from_secs(20))),
        }
    }

    /// Whether there is time left.
    pub fn is_left(&self) -> bool {
        self.strokes > 0 && self.until.is_none_or(|u| std::time::Instant::now() < u)
    }
}

impl Budget {
    fn stroke(&mut self) {
        self.strokes = self.strokes.saturating_sub(1);
    }
}

impl CommandSink for Budget {
    fn move_to(&mut self, _: Fixed, _: Fixed) {
        self.stroke();
    }
    fn line_to(&mut self, _: Fixed, _: Fixed) {
        self.stroke();
    }
    fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed) {
        self.stroke();
    }
    fn close(&mut self) {}
}

/// Whether a font in the form that OpenType fonts with curves of PostScript
/// have in a PDF can be read, with each of its letters.
pub fn is_curved_font(data: &[u8], budget: &mut Budget) -> bool {
    let Ok(font) = CffFontRef::new_cff(data, 0, None) else {
        return false;
    };
    let count = font.num_glyphs();
    let mut is_whole = |i: u32| {
        let id = GlyphId::new(i);
        let part = font.subfont_index(id).unwrap_or(0);
        let Ok(part) = font.subfont(part, &[]) else {
            return false;
        };
        budget.is_left() && font.evaluate_charstring(&part, id, &[], budget).is_ok()
    };
    (1..=65_536).contains(&count) && (0..count).all(&mut is_whole)
}

/// The same for a font with curves of TrueType.
pub fn is_true_font(data: &[u8]) -> bool {
    let Ok(font) = FontRef::new(data) else {
        return false;
    };
    // Each table is as it was written.
    let is_sound = |table: &read_fonts::TableRecord| {
        let from = table.offset() as usize;
        let body = data.get(from..from.saturating_add(table.length() as usize));
        body.is_some_and(|body| table.tag() == *b"head" || sum(body) == table.checksum())
    };
    let (Ok(loca), Ok(glyf), Ok(maxp)) = (font.loca(None), font.glyf(), font.maxp()) else {
        return false;
    };
    let count = maxp.num_glyphs();
    // None of them stands twice or lies in another one.
    let records = font.table_directory().table_records();
    let size: usize = records.iter().map(|t| t.length() as usize).sum();
    let is_in_order = records.windows(2).all(|w| w[0].tag() < w[1].tag());
    if records.len() > 64 || size > data.len() || !is_in_order {
        return false;
    }
    // Letters may be put together of others, but not of themselves.
    let mut parts = Vec::with_capacity(usize::from(count));
    for i in 0..u32::from(count) {
        let Ok(letter) = loca.get_glyf(GlyphId::new(i), &glyf) else {
            return false;
        };
        parts.push(match letter {
            Some(Glyph::Composite(all)) => all.components().map(|c| c.glyph.to_u32()).collect(),
            _ => Vec::new(),
        });
    }
    font.table_directory().table_records().iter().all(is_sound)
        && font.head().is_ok()
        && font.hmtx().is_ok()
        && count > 0
        && is_without_circles(&parts)
}

/// Whether letters are put together only of letters that are there and that do
/// not hold them.
fn is_without_circles(parts: &[Vec<u32>]) -> bool {
    /// How many of them may lie in each other; fonts have two or three.
    const DEPTH: usize = 16;
    let mut is_done: Vec<bool> = parts.iter().map(Vec::is_empty).collect();
    let mut left: Vec<usize> = (0..parts.len()).filter(|i| !is_done[*i]).collect();
    for _ in 0..DEPTH {
        let (now, later): (Vec<_>, Vec<_>) = left.into_iter().partition(|i| {
            let mut all = parts[*i].iter();
            all.all(|p| is_done.get(*p as usize) == Some(&true))
        });
        for i in now {
            is_done[i] = true;
        }
        left = later;
        if left.is_empty() {
            return true;
        }
    }
    false
}

/// The sum over a table of a font.
fn sum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0_u32, |sum, part| {
        let mut four = [0; 4];
        four[..part.len()].copy_from_slice(part);
        sum.wrapping_add(u32::from_be_bytes(four))
    })
}

/// What lies on the stack of a program while it runs.
#[derive(Clone, Copy)]
enum Held {
    /// A number: which one if it is always the same, and where it was made.
    Number(Option<f64>, usize),
    /// Whether the number that was made there is at most as large as another.
    Truth(Option<(usize, f64)>),
}

/// Goes through a program for the colours of a gradient without running it.
/// Gives how many numbers it leaves behind, if that is always the same, and if
/// nothing in it can fail.
pub fn outcome(program: &[u8], inputs: usize) -> Option<usize> {
    let is_end = |b: &u8| b.is_ascii_whitespace() || matches!(b, b'{' | b'}');
    let mut words: Vec<&[u8]> = Vec::new();
    let mut at = 0;
    while let Some(b) = program.get(at) {
        let len = match b {
            b'{' | b'}' => 1,
            _ => program[at..].iter().take_while(|b| !is_end(b)).count(),
        };
        if len > 0 {
            words.push(&program[at..at + len]);
        }
        at += len.max(1);
        if words.len() > 100_000 {
            return None;
        }
    }
    if words.first()? != b"{" {
        return None;
    }
    let mut steps = Steps {
        words,
        at: 0,
        larger: Vec::new(),
        is_idle: false,
    };
    let mut stack: Vec<Held> = (0..inputs)
        .map(|i| Held::Number(None, usize::MAX - i))
        .collect();
    steps.run(&mut stack, 0)?;
    let is_number = |h: &Held| matches!(h, Held::Number(..));
    (steps.at == steps.words.len() && stack.iter().all(is_number)).then_some(stack.len())
}

struct Steps<'p> {
    words: Vec<&'p [u8]>,
    at: usize,
    /// Which numbers are known to be larger than others here.
    larger: Vec<(usize, f64)>,
    /// Whether this is never reached.
    is_idle: bool,
}

impl Steps<'_> {
    fn is_next(&self, word: &[u8]) -> bool {
        self.words.get(self.at).is_some_and(|w| *w == word)
    }

    /// Goes through what stands in braces, beginning with the first one.
    fn run(&mut self, stack: &mut Vec<Held>, depth: usize) -> Option<()> {
        use Held::{Number, Truth};
        if depth > 120 {
            return None;
        }
        self.at += 1;
        loop {
            let word = *self.words.get(self.at)?;
            if word == b"{" {
                self.choose(stack, depth)?;
                continue;
            }
            let place = self.at;
            self.at += 1;
            if word == b"}" {
                return Some(());
            }
            if let Some(n) = super::sound::number(word) {
                stack.push(Number(Some(n), place));
                if stack.len() > 90 {
                    return None;
                }
                continue;
            }
            let mut pop = || match stack.pop()? {
                Number(n, from) => Some((n, from)),
                Truth(_) => None,
            };
            let found = match word {
                b"abs" | b"neg" | b"floor" | b"truncate" | b"cvi" | b"cvr" => {
                    pop()?;
                    Number(None, place)
                }
                b"add" | b"sub" | b"mul" => {
                    let ((b, _), (a, _)) = (pop()?, pop()?);
                    let sure = a.zip(b).map(|(a, b)| match word {
                        b"add" => a + b,
                        b"sub" => a - b,
                        _ => a * b,
                    });
                    Number(sure, place)
                }
                b"atan" => {
                    let ((b, _), (a, _)) = (pop()?, pop()?);
                    // There is no angle of nothing.
                    if (a, b) == (Some(0.0), Some(0.0)) {
                        return None;
                    }
                    Number(None, place)
                }
                b"div" | b"mod" => {
                    let (by, _) = pop()?;
                    pop()?;
                    // Two colours at one place have nothing between them, and
                    // are never mixed.
                    by.filter(|n| *n != 0.0 || self.is_idle)?;
                    Number(None, place)
                }
                b"ge" | b"gt" | b"le" | b"lt" => {
                    let ((b, _), (_, from)) = (pop()?, pop()?);
                    Truth(b.filter(|_| word == b"le").map(|b| (from, b)))
                }
                b"and" => {
                    let (Truth(_), Truth(_)) = (stack.pop()?, stack.pop()?) else {
                        return None;
                    };
                    Truth(None)
                }
                b"pop" => {
                    stack.pop()?;
                    continue;
                }
                b"dup" => *stack.last()?,
                b"exch" => {
                    let last = stack.len().checked_sub(2)?;
                    stack.swap(last, last + 1);
                    continue;
                }
                b"index" => {
                    let n = whole(pop()?.0?)?;
                    let place = stack.len().checked_sub(usize::try_from(n).ok()? + 1)?;
                    stack[place]
                }
                b"roll" => {
                    let by = whole(pop()?.0?)?;
                    let count = usize::try_from(whole(pop()?.0?)?).ok().filter(|n| *n > 0)?;
                    let from = stack.len().checked_sub(count)?;
                    stack[from..].rotate_right(by.rem_euclid(count as i64) as usize);
                    continue;
                }
                _ => return None,
            };
            stack.push(found);
        }
    }

    /// How many numbers stand alone in the part that begins at a place:
    /// `{ 1 0 0 }`. 0 if there is anything else.
    fn colors(&self, place: usize) -> usize {
        match self.words.get(place..self.at) {
            Some([b"{", all @ .., b"}"])
                if all.iter().all(|w| super::sound::number(w).is_some()) =>
            {
                all.len()
            }
            _ => 0,
        }
    }

    /// One or two parts in braces, and the word that decides between them.
    fn choose(&mut self, stack: &mut Vec<Held>, depth: usize) -> Option<()> {
        use Held::{Number, Truth};
        let Truth(limit) = stack.pop()? else {
            return None;
        };
        let place = self.at;
        let (was_idle, known) = (self.is_idle, self.larger.len());
        let mut one = stack.clone();
        self.is_idle |= limit.is_some_and(|(from, n)| {
            let mut all = self.larger.iter();
            all.any(|(f, than)| *f == from && *than >= n)
        });
        self.run(&mut one, depth + 1)?;
        self.is_idle = was_idle;
        let mut other = std::mem::take(stack);
        let mut wanted: &[u8] = b"if";
        let second = self.at;
        if self.is_next(b"{") {
            self.larger.extend(limit);
            self.run(&mut other, depth + 1)?;
            self.larger.truncate(known);
            wanted = b"ifelse";
        }
        // Behind its end a gradient leaves the place under its last colour,
        // which all programs take from the top.
        // Nothing may come after it that would reach that place.
        let is_last = self.words[self.at.min(self.words.len())..]
            .iter()
            .all(|w| matches!(*w, b"}" | b"ifelse"));
        let colors = if is_last { self.colors(second) } else { 0 };
        if colors > 0 && colors <= one.len() && other.len() == one.len() + 1 {
            other.remove(one.len() - colors);
        }
        if !self.is_next(wanted) || one.len() != other.len() {
            return None;
        }
        for (a, b) in one.iter().zip(other) {
            stack.push(match (*a, b) {
                (Truth(_), Truth(_)) => Truth(None),
                (Number(a, x), Number(b, y)) if x == y && a == b => Number(a, x),
                (Number(..), Number(..)) => Number(None, place),
                _ => return None,
            });
        }
        self.at += 1;
        Some(())
    }
}

fn whole(n: f64) -> Option<i64> {
    (n.fract() == 0.0 && n.abs() < 1000.0).then_some(n as i64)
}

#[cfg(test)]
mod tests {
    use super::{is_without_circles, outcome};

    #[test]
    fn letters_made_of_themselves_are_found() {
        let is = |parts: &[&[u32]]| {
            is_without_circles(&parts.iter().map(|p| p.to_vec()).collect::<Vec<_>>())
        };
        assert!(is(&[&[], &[0, 2], &[0]]));
        assert!(!is(&[&[0]]));
        assert!(!is(&[&[], &[2], &[1]]));
        assert!(!is(&[&[], &[2]]));
    }

    #[test]
    fn programs_that_can_fail_are_found() {
        for (program, left) in [
            ("{pop 1 1 1}", 4),
            ("{exch 3 sub exch dup 0 lt {pop 0.5} if 2 div}", 2),
            ("{pop dup 0.5 gt {pop 1 0 0} {0 0} ifelse}", 3),
            // Two colours at one place.
            (
                "{pop dup 3 le {pop 0} {dup 3 le {3 3 sub div} {pop 1} ifelse} ifelse}",
                1,
            ),
            ("{pop dup 3 le {pop 1 0} {1 0} ifelse}", 2),
            ("{pop dup 3 le {pop 1 0} {1 1} ifelse}", 2),
            ("{pop dup 3 le {3 div dup} {1 1} ifelse}", 2),
            ("{4 1 index 2 index mul 3 1 roll pop pop}", 2),
        ] {
            assert_eq!(outcome(program.as_bytes(), 2), Some(left), "{program}");
        }
        for program in [
            "",
            "pop 1 1 1",
            "{pop pop pop 1}",
            "{pop 1}{pop 1}",
            "{pop if 1}",
            "{1 0 div}",
            "{1 3 3 sub div}",
            "{0 0 atan}",
            "{dup div}",
            "{pop dup 3 le {pop 1 0} {1 1 add 1} ifelse}",
            "{pop dup 3 le {1 0} {pop 1 0} ifelse}",
            // What was left behind is reached later.
            "{exch dup 3 le {pop 1 0} {1 0} ifelse pop}",
            "{exch dup 3 le {pop pop 1 0 0}{exch dup 50 ge {pop 1 1}{1 0} ifelse pop pop dup 3 le {3 3 sub div pop 1 0 0}{pop 0 1 0} ifelse} ifelse}",
            "{pop dup 3 le {pop 0} {dup 4 le {3 3 sub div} {pop 1} ifelse} ifelse}",
            "{dup 3 le {pop 0} {exch dup 3 le {3 3 sub div} {pop 1} ifelse} ifelse pop}",
            "{50 index}",
            "{0 1 roll}",
            "{0 gt {1} if}",
            "{0 gt}",
            "{1 and}",
            "{{1} {2}}",
            "{1 2 moveto}",
            "{pop 4294967297}",
            "{1",
        ] {
            assert_eq!(outcome(program.as_bytes(), 2), None, "{program}");
        }
        let deep = "{".repeat(300) + &"}".repeat(300);
        assert_eq!(outcome(deep.as_bytes(), 2), None);
    }
}
