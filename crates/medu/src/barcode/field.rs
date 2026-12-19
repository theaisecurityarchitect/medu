//! Counting in finite fields, and the check words of Reed and Solomon.

/// A field with a power of two of elements.
pub struct Field {
    exp: Vec<u16>,
    log: Vec<u16>,
}

impl Field {
    /// A field of `size` elements; `poly` says how it wraps around.
    pub fn new(size: usize, poly: usize) -> Self {
        let mut exp = vec![0; size - 1];
        let mut log = vec![0; size];
        let mut x = 1;
        for (i, e) in exp.iter_mut().enumerate() {
            *e = x as u16;
            log[x] = i as u16;
            x <<= 1;
            if x >= size {
                x ^= poly;
            }
        }
        Self { exp, log }
    }

    fn power(&self, n: usize) -> u16 {
        self.exp[n % self.exp.len()]
    }

    fn times(&self, a: u16, b: u16) -> u16 {
        if a == 0 || b == 0 {
            return 0;
        }
        self.power(usize::from(self.log[usize::from(a)]) + usize::from(self.log[usize::from(b)]))
    }

    /// The check words for some data. The roots begin with the first power.
    pub fn checks(&self, data: impl IntoIterator<Item = u16>, count: usize) -> Vec<u16> {
        // The product of (x - root), the highest power left out.
        let mut divisor = vec![0u16; count];
        divisor[count - 1] = 1;
        for i in 1..=count {
            let root = self.power(i);
            for j in 0..count {
                divisor[j] = self.times(divisor[j], root);
                if let Some(next) = divisor.get(j + 1).copied() {
                    divisor[j] ^= next;
                }
            }
        }
        let mut rest = vec![0u16; count];
        for d in data {
            let factor = d ^ rest[0];
            rest.rotate_left(1);
            rest[count - 1] = 0;
            for (r, d) in rest.iter_mut().zip(&divisor) {
                *r ^= self.times(*d, factor);
            }
        }
        rest
    }
}
