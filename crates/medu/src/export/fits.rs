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

/// Goes through a program for the colours of a gradient, which has to be
/// written just as the library that makes PDF files writes it: first the place
/// in the gradient, then, for one that repeats itself, the same place in its
/// first turn, then the colours, one `if` within the other. Gives how many
/// numbers a colour has. `reach` is the largest number that goes in.
pub fn outcome(program: &[u8], inputs: usize, reach: f64) -> Option<usize> {
    if program.len() > 1_000_000 || inputs != 2 {
        return None;
    }
    let text = std::str::from_utf8(program).ok()?;
    // Braces stand for themselves, also without a space around them.
    let mut all: Vec<&str> = Vec::new();
    for word in text.split_ascii_whitespace() {
        all.extend(word.split_inclusive(['{', '}']).flat_map(|part| {
            let cut = part.len() - usize::from(part.ends_with(['{', '}']));
            let (before, brace) = part.split_at(cut);
            [before, brace].into_iter().filter(|w| !w.is_empty())
        }));
    }
    let mut words = Words(all.iter().copied());
    words.are("{")?;
    // The angle around a point, or the way along a line.
    let (first, is_turn) = match words.0.clone().next()? {
        "pop" => {
            words.are("pop")?;
            (words.0.clone(), false)
        }
        _ => {
            // The point lies where the coordinates begin.
            (words.number()? == 0.0).then_some(())?;
            words.are("sub exch")?;
            (words.number()? == 0.0).then_some(())?;
            words.are("sub dup dup 0.0001 lt exch -0.0001 gt and { pop 0.0001 } if atan")?;
            (words.0.clone(), true)
        }
    };
    if words.0.next()? == "dup" {
        words.0 = first;
    } else {
        words.0 = first;
        let (length, from) = (words.number()?, words.number()?);
        // The number of the turn has to be one that programs can count to.
        let reach = if is_turn { 360.0 } else { reach };
        let turns = (reach + from.abs()) / length;
        (length > 0.0 && turns < 1e9).then_some(())?;
        words.are("2 index 1 index sub dup 3 index div floor exch 1 index 4 index mul sub")?;
        words.are("exch cvi abs 2 mod 0 gt")?;
        match words.0.next()? {
            "pop" => {}
            "{" => words.are("2 index exch sub } if")?,
            _ => return None,
        }
        words.are("add 3 1 roll pop pop")?;
    }
    let (mut depth, mut count) = (0, None);
    // Where the parts end: each one begins where the last one ended, so that
    // there is a colour for every place.
    let mut ends: Vec<f64> = Vec::new();
    loop {
        let before = words.0.clone();
        if words.0.next()? != "dup" {
            // The last colour goes on for ever.
            words.0 = before;
            let last = words.colors()?;
            (*count.get_or_insert(last) == last).then_some(())?;
            break;
        }
        depth += 1;
        // More are too deep for some programs.
        (depth <= 100).then_some(())?;
        let end = words.number()?;
        words.are("le {")?;
        let before = words.0.clone();
        let now = if words.0.next()? == "pop" {
            // Two colours at one place have nothing between them.
            ends.last().is_none_or(|e| *e == end).then_some(())?;
            words.colors()?
        } else {
            words.0 = before;
            words.between(&mut ends, end)?
        };
        ends.push(end);
        (*count.get_or_insert(now) == now).then_some(())?;
        words.are("{")?;
    }
    for _ in 0..depth {
        words.are("ifelse }")?;
    }
    let (first, last) = (*ends.first()?, *ends.last()?);
    if is_turn {
        (first >= 0.0 && last <= 360.0).then_some(())?;
    }
    // Shorter parts could vanish in numbers with few digits.
    let whole = last - first;
    (whole == 0.0 || whole > 1e-6).then_some(())?;
    let least = whole * 1e-6;
    let is_long = ends
        .windows(2)
        .all(|two| two[1] == two[0] || two[1] - two[0] >= least);
    (words.0.next().is_none() && is_long).then_some(count?)
}

/// The words of a program.
struct Words<'p>(std::iter::Copied<std::slice::Iter<'p, &'p str>>);

impl Words<'_> {
    /// Whether these come next.
    fn are(&mut self, wanted: &str) -> Option<()> {
        let mut all = wanted.split(' ');
        all.all(|w| self.0.next() == Some(w)).then_some(())
    }

    /// A number as programs keep it.
    fn number(&mut self) -> Option<f64> {
        let n = super::sound::number(self.0.next()?.as_bytes())?;
        Some(f64::from(n as f32))
    }

    /// A share of a colour.
    fn share(&mut self) -> Option<f64> {
        self.number().filter(|n| (0.0..=1.0).contains(n))
    }

    /// The shares of a colour and the end of the part.
    fn colors(&mut self) -> Option<usize> {
        let mut count = 0;
        loop {
            let before = self.0.clone();
            if self.0.next()? == "}" {
                break;
            }
            self.0 = before;
            self.share()?;
            count += 1;
            (count <= 4).then_some(())?;
        }
        (count > 0).then_some(count)
    }

    /// The way from one colour to the next one, and the end of the part. The
    /// first part is also for what lies before it, so it has one colour.
    fn between(&mut self, ends: &mut Vec<f64>, wanted: f64) -> Option<usize> {
        let from = self.number()?;
        let is_first = ends.is_empty();
        if is_first {
            ends.push(from);
        }
        (ends.last() == Some(&from)).then_some(())?;
        self.are("sub")?;
        let to = self.number()?;
        (to == wanted && to > from).then_some(())?;
        (self.number()? == from).then_some(())?;
        self.are("sub div")?;
        let mut count = 0;
        loop {
            let before = self.0.clone();
            let word = self.0.next()?;
            let is_index = self.0.next()? == "index";
            if !is_index {
                self.0 = before;
                break;
            }
            (word == count.to_string()).then_some(())?;
            let one = self.share()?;
            self.are("exch")?;
            let other = self.share()?;
            (!is_first || other == one).then_some(())?;
            (self.share()? == one).then_some(())?;
            self.are("sub mul add")?;
            count += 1;
        }
        (self.0.next()? == (count + 1).to_string()).then_some(())?;
        self.are("-1 roll pop }")?;
        (1..=4).contains(&count).then_some(count)
    }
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
        let is = |program: &str| outcome(program.as_bytes(), 2, 1000.0);
        let line = "{ pop dup 0.0 le { pop 1.0 0.0 } { dup 5.0 le \
            { 0.0 sub 5.0 0.0 sub div 0 index 1.0 exch 0.5 1.0 sub mul add \
            1 index 0.0 exch 0.5 0.0 sub mul add 3 -1 roll pop } \
            { 0.5 0.5 } ifelse } ifelse }";
        assert_eq!(is(line), Some(2));
        let again = "pop 5.0 0.0 2 index 1 index sub dup 3 index div floor exch \
            1 index 4 index mul sub exch cvi abs 2 mod 0 gt { 2 index exch sub } if \
            add 3 1 roll pop pop dup";
        let again = line.replacen("pop dup", again, 1);
        assert_eq!(is(&again), Some(2));
        let short = "{ pop dup 1.0 le { pop 0.5 } {0.5} ifelse }";
        assert_eq!(is(short), Some(1));
        let turn = line.replacen(
            "pop dup",
            "0.0 sub exch 0.0 sub dup dup 0.0001 lt exch -0.0001 gt and \
             { pop 0.0001 } if atan dup",
            1,
        );
        assert_eq!(is(&turn), Some(2));
        let hard = line.replacen(
            "{ 0.5 0.5 }",
            "{ dup 5.0 le { pop 1.0 1.0 } { 0.5 0.5 } ifelse }",
            1,
        );
        assert_eq!(is(&hard), Some(2));
        let even = "{ pop dup 5.0 le { 1.0 sub 5.0 1.0 sub div 0 index 0.5 exch 0.5 0.5 sub \
            mul add 2 -1 roll pop } { 0.5 } ifelse }";
        assert_eq!(is(even), Some(1));
        for (good, from, to) in [
            (even, "0.5 exch 0.5 0.5 sub", "0.5 exch 0.6 0.5 sub"),
            (even, "1.0 sub 5.0 1.0 sub", "0.0 sub 5.0 1.0 sub"),
            (&hard, "dup 5.0 le { pop", "dup 6.0 le { pop"),
            (&hard, "dup 5.0 le { pop", "dup 4.0 le { pop"),
            (line, "0.0 le", "-1.0 le"),
            (line, "0.0 le", "1.0 le"),
            (&turn, "exch 0.0 sub", "exch 3.0 sub"),
            (&turn, "dup 0.0 le", "dup -1.0 le"),
            (line, "5.0 0.0 sub div", "5.0 5.0 sub div"),
            (line, "0.0 sub 5.0 0.0 sub", "5.0 sub 5.0 5.0 sub"),
            (line, "0.5 0.5 }", "0.5 }"),
            (line, "0.5 0.5 }", "0.5 0.5 pop }"),
            (line, "0.5 0.5 }", "0.5 1.5 }"),
            (line, "3 -1 roll", "2 -1 roll"),
            (line, "1 index", "2 index"),
            (line, "pop dup", "dup"),
            (line, "ifelse }", "ifelse pop }"),
            (line, "} ifelse }", "} ifelse } 1"),
            (&again, "pop 5.0", "pop 0.0"),
            (&again, "pop 5.0", "pop 0.0000001"),
            (&again, "cvi abs", "abs"),
            (&again, "2 mod", "0 mod"),
            (&turn, "{ pop 0.0001 }", "{ pop 0.0 }"),
            (&turn, "-0.0001 gt and", "-0.0001 lt and"),
        ] {
            let program = good.replacen(from, to, 1);
            assert_ne!(program, good);
            assert_eq!(is(&program), None, "{program}");
        }
        // A part that is too short for numbers with few digits.
        let tiny = "0.00000000000000000000000000000000000001";
        let program = hard
            .replacen("0.0 le", "-5.0 le", 1)
            .replace("0.0 sub", "-5.0 sub");
        assert_eq!(is(&program), None);
        let thin = line.replacen("5.0 le", &format!("{tiny} le"), 1);
        let thin = thin.replacen("5.0 0.0 sub", &format!("{tiny} 0.0 sub"), 1);
        assert_eq!(is(&thin), None);
        let after = format!(
            "{{ dup 5.0 le {{ {tiny} sub 5.0 {tiny} sub div 0 index 0.5 exch \
            0.5 0.5 sub mul add 1 index 0.5 exch 0.5 0.5 sub mul add 3 -1 roll pop }} \
            {{ 0.5 0.5 }} ifelse }}"
        );
        assert_eq!(is(&thin.replacen("{ 0.5 0.5 }", &after, 1)), None);
        for program in [
            "",
            "{ }",
            "{ pop }",
            "{ pop pop 1 0 div 0 0 }",
            "{ 0.0 0.0 atan }",
        ] {
            assert_eq!(is(program), None, "{program}");
        }
        let deep = "{ pop ".to_owned() + &"dup 1.0 le { pop 1.0 } { ".repeat(200);
        assert_eq!(is(&deep), None);
    }
}
