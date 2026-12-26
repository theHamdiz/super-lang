//! Floating-point values as bit patterns: what the operations give for known inputs.
//!
//! A bank of width 64 has the `f64` of the machine. The formats of 8 and 16 bits exist so
//! that tests can compare the circuits with these functions on every input.

/// The layout of a float: one sign bit, `exp` bits of exponent and `frac` bits of fraction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub exp: usize,
    pub frac: usize,
}

impl Format {
    pub fn of(width: u32) -> Self {
        let (exp, frac) = match width {
            64 => (11, 52),
            16 => (5, 10),
            8 => (4, 3),
            _ => unreachable!("there is no float of {width} bits"),
        };
        Self { exp, frac }
    }

    pub fn bias(self) -> i64 {
        (1 << (self.exp - 1)) - 1
    }

    /// The one NaN that operations give.
    fn nan(self) -> u64 {
        (((1 << self.exp) - 1) << self.frac) | (1 << (self.frac - 1))
    }

    /// The value of a pattern.
    pub fn decode(self, bits: u64) -> f64 {
        if self.exp == 11 {
            return f64::from_bits(bits);
        }
        let top = (1 << self.exp) - 1;
        let sign = if bits >> (self.exp + self.frac) & 1 == 1 {
            -1.0
        } else {
            1.0
        };
        let exp = (bits >> self.frac & top) as i64;
        let frac = (bits & ((1 << self.frac) - 1)) as f64;
        let unit = |exp: i64| 2f64.powi((exp - self.bias() - self.frac as i64) as i32);
        sign * match exp {
            0 => frac * unit(1),
            e if e == top as i64 && frac == 0.0 => f64::INFINITY,
            e if e == top as i64 => f64::NAN,
            e => (frac + (1u64 << self.frac) as f64) * unit(e),
        }
    }

    /// The nearest pattern, to an even one from the middle. Results of the small formats are
    /// exact in `x`, or far enough from the middle of two of their numbers.
    pub fn encode(self, x: f64) -> u64 {
        if x.is_nan() {
            return self.nan();
        }
        if self.exp == 11 {
            return x.to_bits();
        }
        let sign = u64::from(x.is_sign_negative()) << (self.exp + self.frac);
        let infinity = ((1 << self.exp) - 1) << self.frac;
        let size = x.abs();
        if size == 0.0 {
            return sign;
        }
        if size.is_infinite() {
            return sign | infinity;
        }
        let exp = ((size.to_bits() >> 52) as i64 - 1023 + self.bias()).max(1);
        let unit = 2f64.powi((exp - self.bias() - self.frac as i64) as i32);
        // A fraction that has all its bits set runs over into the next exponent.
        let steps = (size / unit).round_ties_even() as u64 + ((exp as u64 - 1) << self.frac);
        sign | steps.min(infinity)
    }
}
