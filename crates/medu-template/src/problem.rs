//! What is wrong with a document, and how to say it.

use std::fmt;

/// One thing that is wrong with a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Where the value is, as a JSON Pointer such as `/content/3/columns`.
    /// Empty for the document itself.
    pub path: String,
    /// What is wrong.
    pub message: String,
    /// How to put it right, if that can be told.
    pub hint: Option<String>,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = if self.path.is_empty() {
            "(document)"
        } else {
            &self.path
        };
        write!(f, "{path}: {}", self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, " ({hint})")?;
        }
        Ok(())
    }
}

/// The closest of `options` to `word`, if one is close enough to be a likely
/// misspelling.
pub fn closest<'s>(word: &str, options: impl IntoIterator<Item = &'s str>) -> Option<&'s str> {
    let word_l = word.to_ascii_lowercase();
    let mut best: Option<(usize, &str)> = None;
    for opt in options {
        let d = distance(&word_l, &opt.to_ascii_lowercase());
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, opt));
        }
    }
    let (d, opt) = best?;
    let limit = (word.chars().count().max(opt.chars().count()) / 3).max(1);
    (d <= limit).then_some(opt)
}

/// Edit distance with transpositions, bounded to short inputs.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(64).collect();
    let b: Vec<char> = b.chars().take(64).collect();
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(prev2[j - 2] + 1);
            }
            cur[j] = d;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// A hint listing what would have been accepted, leading with the best guess.
pub fn suggest(word: &str, options: &[&str]) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    // A document may define thousands of names.
    const SHOWN: usize = 100;
    let mut list = String::new();
    for (i, option) in options.iter().enumerate() {
        if i == SHOWN || list.len() + option.len() > 4000 {
            list.push_str(", …");
            break;
        }
        if i > 0 {
            list.push_str(", ");
        }
        list.push_str(option);
    }
    Some(match closest(word, options.iter().copied()) {
        Some(c) => format!("did you mean \"{c}\"? allowed: {list}"),
        None => format!("allowed: {list}"),
    })
}
