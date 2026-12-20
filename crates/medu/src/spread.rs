//! How measured values spread: the ranges of a histogram and the quarters of a
//! box plot.

/// The most ranges a histogram has.
pub const MAX_BINS: usize = 100;
/// The most ranges it chooses by itself.
const USUAL_BINS: f64 = 30.0;

/// The value below which a share of sorted values lies, between two of them if
/// need be. It counts the way that leaves room for values beyond the ones that
/// were measured, as `QUARTILE.EXC` does in spreadsheets.
fn quantile(sorted: &[f64], share: f64) -> f64 {
    let Some(last) = sorted.len().checked_sub(1) else {
        return 0.0;
    };
    let at = (share * (last as f64 + 2.0) - 1.0).clamp(0.0, last as f64);
    let i = at.floor() as usize;
    let (a, b) = (sorted[i], sorted[(i + 1).min(last)]);
    a + (b - a) * at.fract()
}

/// The next of some round numbers, times a power of ten.
fn round_up(raw: f64, round: &[f64]) -> f64 {
    let power = 10f64.powf(raw.log10().floor());
    let found = round.iter().map(|n| n * power);
    found.fold(10.0 * power, |best, n| {
        if n >= raw * 0.999_999 {
            best.min(n)
        } else {
            best
        }
    })
}

/// The ranges of a histogram.
#[derive(Debug, Clone, PartialEq)]
pub struct Bins {
    /// Where each begins, and at the end where the last one ends.
    pub edges: Vec<f64>,
    /// How many values fall into each.
    pub counts: Vec<usize>,
    /// Whether each range holds a single whole number, where it begins.
    pub single: bool,
}

impl Bins {
    /// Sorts values into ranges: so many of them, or so wide ones, or those
    /// that suit the values. `None` if there are no values or if that would
    /// be too many ranges.
    pub fn of(values: &[Option<f64>], bins: Option<u32>, width: Option<f64>) -> Option<Self> {
        let mut sorted: Vec<f64> = values.iter().flatten().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let (low, high) = (*sorted.first()?, *sorted.last()?);
        let whole = sorted.iter().all(|v| v.fract() == 0.0);
        let edges = match (width, bins) {
            (Some(width), _) => of_width(low, high, width, whole)?,
            (None, Some(n)) => of_count(low, high, (n as usize).clamp(1, MAX_BINS), whole),
            (None, None) => usual(&sorted, whole)
                .filter(|e| grow(e))
                .unwrap_or_else(|| of_count(low, high, 1, whole)),
        };
        if !grow(&edges) {
            return None;
        }
        // A value at an end belongs to the range that begins there; only the
        // last range keeps both of its ends.
        let mut counts = vec![0; edges.len() - 1];
        for v in &sorted {
            let before = edges.partition_point(|e| e <= v);
            let i = before.saturating_sub(1).min(counts.len() - 1);
            counts[i] += 1;
        }
        let single = whole
            && edges
                .windows(2)
                .all(|e| e[0].fract() == 0.0 && e[1] - e[0] == 1.0);
        Some(Self {
            edges,
            counts,
            single,
        })
    }
}

impl Bins {
    /// How many decimal places tell the ends apart. Ends that are not round
    /// need no more than a hundredth of a range.
    pub fn places(&self) -> i32 {
        let width = self.edges[1] - self.edges[0];
        places(&self.edges, width)
    }
}

/// How many decimal places show these values to within a hundredth of `span`.
pub fn places(values: &[f64], span: f64) -> i32 {
    let fits = |p: &i32| {
        let by = 10f64.powi(*p);
        let near = |v: &f64| ((v * by).round() / by - v).abs() <= span * 5e-3;
        !by.is_finite() || values.iter().all(near)
    };
    (0..=300).find(fits).unwrap_or(0)
}

/// A value with so many decimal places.
pub fn rounded(value: f64, places: i32) -> f64 {
    let by = 10f64.powi(places);
    let near = (value * by).round() / by;
    if near.is_finite() { near } else { value }
}

/// The narrowest round width that gives few enough ranges.
pub fn narrowest(values: &[Option<f64>]) -> f64 {
    let all = values.iter().flatten().copied();
    let (low, high) = all.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
        (l.min(v), h.max(v))
    });
    round_up(
        (high - low).max(1e-290) / (MAX_BINS as f64 - 2.0),
        &[1.0, 2.0, 2.5, 5.0],
    )
}

fn grow(edges: &[f64]) -> bool {
    edges.len() > 1 && edges.windows(2).all(|e| e[0] < e[1])
}

/// Ranges of one width that begin at multiples of it.
fn of_width(low: f64, high: f64, width: f64, whole: bool) -> Option<Vec<f64>> {
    // A value that is a multiple is one, whatever the division leaves.
    let place = |v: f64| {
        let q = v / width;
        if (q - q.round()).abs() <= 1e-9 * q.abs().max(1.0) {
            q.round()
        } else {
            q
        }
    };
    let first = place(low).floor();
    // Whole numbers never share the last range with the next one's first.
    let count = if whole && width.fract() == 0.0 {
        place(high).floor() - first + 1.0
    } else {
        (place(high).ceil() - first).max(1.0)
    };
    if !(1.0..=MAX_BINS as f64).contains(&count) {
        return None;
    }
    let all = (0..=count as u32).map(|i| {
        let edge = (first + f64::from(i)) * width;
        // Whole numbers are exact as they are.
        if width.fract() == 0.0 {
            edge
        } else {
            tidy(edge)
        }
    });
    Some(all.collect())
}

/// Without what a computer adds to 3 * 0.1.
fn tidy(v: f64) -> f64 {
    format!("{v:.13e}").parse().unwrap_or(v)
}

/// So many ranges, with round ends if none of them is empty at the sides then.
fn of_count(low: f64, high: f64, count: usize, whole: bool) -> Vec<f64> {
    const FINE: [f64; 14] = [
        1.0, 1.2, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 7.0, 7.5, 8.0, 10.0,
    ];
    let raw = (high - low) / count as f64;
    if raw > 0.0 {
        let mut width = round_up(raw, &FINE);
        for _ in 0..4 {
            if let Some(edges) = of_width(low, high, width, whole)
                && edges.len() == count + 1
                && grow(&edges)
            {
                return edges;
            }
            width = round_up(width * 1.001, &FINE);
        }
    }
    let steps = |from: f64, to: f64| -> Vec<f64> {
        (0..=count)
            .map(|i| from + (to - from) * (i as f64 / count as f64))
            .collect()
    };
    let edges = steps(low, high);
    if grow(&edges) {
        return edges;
    }
    // All values are the same, or nearly.
    let by = (low.abs() * 0.05).max(0.5);
    steps(low - by, high + by)
}

/// Ranges that suit the values: the narrower ones of the rules of Freedman and
/// Diaconis and of Sturges, with round ends.
fn usual(sorted: &[f64], whole: bool) -> Option<Vec<f64>> {
    let (low, high) = (*sorted.first()?, *sorted.last()?);
    let n = sorted.len() as f64;
    let range = high - low;
    let mut raw = range / (n.log2().ceil() + 1.0);
    let middle = quantile(sorted, 0.75) - quantile(sorted, 0.25);
    if middle > 0.0 {
        raw = raw.min(2.0 * middle / n.cbrt());
    }
    raw = raw.max(range / USUAL_BINS);
    if whole {
        // A few whole numbers have a range each.
        raw = if range <= 12.0 { 1.0 } else { raw.max(1.0) };
    }
    if raw < 1e-290 {
        return None;
    }
    let round: &[f64] = if whole {
        &[1.0, 2.0, 5.0]
    } else {
        &[1.0, 2.0, 2.5, 5.0]
    };
    of_width(low, high, round_up(raw, round), whole)
}

/// What a box shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    /// The ends of the lines: the last values within one and a half times the
    /// length of the box.
    pub low: f64,
    /// See there.
    pub high: f64,
    /// The quarters: a quarter of all values is below the first, half of them
    /// below the second, the median.
    pub quarters: [f64; 3],
    /// What lies beyond the lines.
    pub outside: Vec<f64>,
}

/// The fewest values that make a box; fewer are shown as they are.
pub const FEWEST: usize = 5;

impl Spread {
    /// How values spread. `None` if there are too few to say.
    pub fn of(values: &[Option<f64>]) -> Option<Self> {
        let mut v: Vec<f64> = values.iter().flatten().copied().collect();
        if v.len() < FEWEST {
            return None;
        }
        v.sort_by(f64::total_cmp);
        let quarters = [0.25, 0.5, 0.75].map(|share| quantile(&v, share));
        let [first, _, third] = quarters;
        let reach = (third - first) * 1.5;
        let within = |x: &f64| (first - reach..=third + reach).contains(x);
        // A line never ends within the box.
        let low = v.iter().find(|x| within(x)).map_or(first, |x| x.min(first));
        let high = v.iter().rev().find(|x| within(x));
        let high = high.map_or(third, |x| x.max(third));
        let outside: Vec<f64> = v.into_iter().filter(|x| !within(x)).collect();
        Some(Self {
            low,
            high,
            quarters,
            outside,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(v: &[f64]) -> Vec<Option<f64>> {
        v.iter().copied().map(Some).collect()
    }

    #[test]
    fn ranges_have_round_ends() {
        let bins = |v: &[f64], n, w| Bins::of(&some(v), n, w).unwrap();
        let ages = [23.0, 31.0, 34.0, 35.0, 38.0, 41.0, 42.0, 42.0, 47.0, 58.0];
        let b = bins(&ages, None, Some(10.0));
        assert_eq!(b.edges, [20.0, 30.0, 40.0, 50.0, 60.0]);
        assert_eq!(b.counts, [1, 4, 4, 1]);
        assert_eq!(bins(&ages, Some(4), None), b);
        // A whole number at the end gets a range of its own.
        let b = bins(&[1.0, 2.0, 2.0, 4.0], None, Some(1.0));
        assert_eq!((b.counts, b.single), (vec![1, 2, 0, 1], true));
        // Others share the last one.
        let b = bins(&[0.1, 0.2, 0.3], None, Some(0.1));
        assert_eq!(b.edges, [0.1, 0.2, 0.3]);
        assert_eq!(b.counts, [1, 2]);
        assert_eq!(
            bins(&[-7.5, 0.0, 4.0], None, Some(5.0)).edges,
            [-10.0, -5.0, 0.0, 5.0]
        );
        assert!(Bins::of(&some(&[0.0, 1000.0]), None, Some(1.0)).is_none());
        assert!(Bins::of(&[None], None, None).is_none());
    }

    #[test]
    fn ranges_hold_all_values_whatever_they_are() {
        let odd = [
            0.0,
            -0.0,
            1e-320,
            -1e-300,
            1e-12,
            0.1,
            0.3,
            1.0,
            7.0,
            99.9,
            -5.5,
            1e15,
            1e15 - 1.0,
            -1e15,
            123_456_789.123,
        ];
        for a in odd {
            for b in odd {
                for c in odd {
                    let v = some(&[a, b, c, b]);
                    for n in [None, Some(1), Some(2), Some(7), Some(100)] {
                        let made = Bins::of(&v, n, None);
                        // Numbers side by side leave no room for more.
                        let Some(b) = made else {
                            assert!(n.is_some(), "{v:?}");
                            continue;
                        };
                        assert_eq!(b.counts.iter().sum::<usize>(), 4);
                        assert!(b.counts.len() <= MAX_BINS);
                        assert!(n.is_none_or(|n| b.counts.len() == n as usize));
                        assert!(b.edges.iter().all(|e| e.is_finite()));
                    }
                }
            }
        }
    }

    #[test]
    fn boxes_show_the_quarters() {
        let s = Spread::of(&some(&[
            11.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0,
        ]));
        let s = s.unwrap();
        assert_eq!((s.low, s.quarters, s.high), (1.0, [3.0, 6.0, 9.0], 11.0));
        let s = Spread::of(&some(&[-3.0, -1.0, 1.0, 2.0, 3.0, 4.0, 5.0, 40.0, -30.0])).unwrap();
        assert_eq!((s.low, s.quarters, s.high), (-3.0, [-2.0, 2.0, 4.5], 5.0));
        assert_eq!(s.outside, [-30.0, 40.0]);
        let s = Spread::of(&some(&[2.0; 6])).unwrap();
        assert_eq!((s.low, s.high, s.outside.len()), (2.0, 2.0, 0));
        assert!(Spread::of(&some(&[1.0, 2.0, 3.0, 4.0])).is_none());
    }
}
