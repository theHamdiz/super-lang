//! What is known about the value of a word: the numbers it lies between, some of its bits, its
//! remainder for some divisor, or the few values that are left.
//!
//! Every operation here keeps all values that are possible. It may keep others too.

/// As many values are kept one by one.
pub const FEW: usize = 12;
/// Larger divisors are not worth the overflow checks.
const LARGEST_DIVISOR: i128 = 1 << 62;

/// Words of `0` bits, as a term bank has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Width(pub u32);

impl Width {
    pub fn mask(self) -> u64 {
        u64::MAX >> (64 - self.0)
    }

    pub fn signed(self, bits: u64) -> i64 {
        let s = 64 - self.0;
        ((bits << s) as i64) >> s
    }

    pub fn min(self) -> i64 {
        i64::MIN >> (64 - self.0)
    }

    pub fn max(self) -> i64 {
        i64::MAX >> (64 - self.0)
    }

    fn sign(self) -> u64 {
        1 << (self.0 - 1)
    }
}

/// `rest` modulo `divisor`. The divisor 0 stands for the number `rest` itself, 1 for no knowledge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Residue {
    pub divisor: i128,
    pub rest: i128,
}

impl Residue {
    pub const ANY: Self = Self {
        divisor: 1,
        rest: 0,
    };

    pub fn exactly(n: i64) -> Self {
        Self {
            divisor: 0,
            rest: i128::from(n),
        }
    }

    pub fn new(divisor: i128, rest: i128) -> Self {
        let divisor = divisor.abs();
        match divisor {
            0 => Self { divisor, rest },
            _ if divisor > LARGEST_DIVISOR => Self::ANY,
            _ => Self {
                divisor,
                rest: rest.rem_euclid(divisor),
            },
        }
    }

    pub fn holds(self, n: i64) -> bool {
        match self.divisor {
            0 => self.rest == i128::from(n),
            1 => true,
            d => i128::from(n).rem_euclid(d) == self.rest,
        }
    }

    /// Of a number that has one of the two.
    pub fn either(self, other: Self) -> Self {
        let d = gcd(gcd(self.divisor, other.divisor), self.rest - other.rest);
        Self::new(d, self.rest)
    }

    /// Of the sum of two numbers.
    pub fn plus(self, other: Self) -> Self {
        match self.rest.checked_add(other.rest) {
            Some(rest) => Self::new(gcd(self.divisor, other.divisor), rest),
            None => Self::ANY,
        }
    }

    pub fn times(self, k: i64) -> Self {
        let k = i128::from(k);
        match (self.divisor.checked_mul(k), self.rest.checked_mul(k)) {
            (Some(d), Some(r)) => Self::new(d, r),
            _ => Self::ANY,
        }
    }

    /// Of a number that has both, or `None` if there is no such number.
    pub fn both(self, other: Self) -> Option<Self> {
        let (a, b) = if self.divisor == 0 || (other.divisor != 0 && self.divisor >= other.divisor) {
            (self, other)
        } else {
            (other, self)
        };
        let distance = b.rest - a.rest;
        let g = gcd(a.divisor, b.divisor);
        let agrees = if g == 0 {
            distance == 0
        } else {
            distance % g == 0
        };
        if !agrees {
            return None;
        }
        if a.divisor == 0 || g == b.divisor {
            return Some(a);
        }
        let step = b.divisor / g;
        let Some(all) = a
            .divisor
            .checked_mul(step)
            .filter(|d| *d <= LARGEST_DIVISOR)
        else {
            return Some(a);
        };
        // `a.rest + a.divisor * n` has the remainder that `b` asks for.
        let n = (distance / g).rem_euclid(step) * inverse(a.divisor / g, step) % step;
        Some(Self::new(all, a.rest + a.divisor * n))
    }

    /// Of `n`, if `k * n` has this one.
    pub fn divided(self, k: i64) -> Option<Self> {
        let k = i128::from(k);
        if self.divisor == 0 {
            return (self.rest % k == 0).then(|| Self::new(0, self.rest / k));
        }
        let g = gcd(k, self.divisor);
        if self.rest % g != 0 {
            return None;
        }
        let d = self.divisor / g;
        let inverse = inverse((k / g).rem_euclid(d.max(1)), d);
        Some(Self::new(d, self.rest / g % d.max(1) * inverse))
    }

    /// Of the quotient, rounded down, of a number with this one by `k > 0`.
    pub fn quotient(self, k: i64) -> Self {
        let k = i128::from(k);
        match self.divisor {
            0 => Self::new(0, self.rest.div_euclid(k)),
            d if d % k == 0 => Self::new(d / k, self.rest.div_euclid(k)),
            _ => Self::ANY,
        }
    }
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The number whose product with `a` leaves 1 when divided by `m`. They have no common divisor.
fn inverse(a: i128, m: i128) -> i128 {
    if m <= 1 {
        return 0;
    }
    let (mut r, mut s) = ((m, a.rem_euclid(m)), (0, 1));
    while r.1 != 0 {
        let q = r.0 / r.1;
        r = (r.1, r.0 - q * r.1);
        s = (s.1, s.0 - q * s.1);
    }
    s.0.rem_euclid(m)
}

/// The values that a word may have. There is always at least one.
#[derive(Clone, Copy, Debug)]
pub struct Fact {
    pub lo: i64,
    pub hi: i64,
    /// The bits that are certainly 0, and those that are certainly 1.
    pub zeros: u64,
    pub ones: u64,
    residue: Residue,
    few: [i64; FEW],
    /// How many of `few` there are, or 0 if the values are not known one by one.
    count: u8,
}

impl PartialEq for Fact {
    fn eq(&self, other: &Self) -> bool {
        (self.lo, self.hi, self.zeros, self.ones) == (other.lo, other.hi, other.zeros, other.ones)
            && self.few() == other.few()
            && (self.count > 0 || self.residue == other.residue)
    }
}

impl Fact {
    pub fn any(w: Width) -> Self {
        Self {
            lo: w.min(),
            hi: w.max(),
            zeros: 0,
            ones: 0,
            residue: Residue::ANY,
            few: [0; FEW],
            count: 0,
        }
    }

    pub fn one(w: Width, n: i64) -> Self {
        let mut few = [0; FEW];
        few[0] = n;
        let bits = n as u64 & w.mask();
        Self {
            lo: n,
            hi: n,
            zeros: !bits & w.mask(),
            ones: bits,
            residue: Residue::ANY,
            few,
            count: 1,
        }
    }

    pub fn truth(w: Width, holds: bool) -> Self {
        Self::one(w, i64::from(holds))
    }

    /// One of `values`, if there are few of them.
    pub fn of(w: Width, values: &mut Vec<i64>) -> Option<Self> {
        values.sort_unstable();
        values.dedup();
        if values.is_empty() || values.len() > FEW {
            return None;
        }
        let mut all = Self::any(w);
        all.few[..values.len()].copy_from_slice(values);
        all.count = values.len() as u8;
        all.settle(w)
    }

    pub fn between(w: Width, lo: i64, hi: i64) -> Option<Self> {
        let all = Self {
            lo,
            hi,
            ..Self::any(w)
        };
        all.settle(w)
    }

    /// The numbers between two wide ones, or all if some of them do not fit.
    pub fn between_wide(w: Width, lo: i128, hi: i128) -> Self {
        if lo < i128::from(w.min()) || hi > i128::from(w.max()) {
            return Self::any(w);
        }
        Self::between(w, lo as i64, hi as i64).unwrap_or(Self::any(w))
    }

    pub fn bits(w: Width, zeros: u64, ones: u64) -> Option<Self> {
        let all = Self {
            zeros: zeros & w.mask(),
            ones: ones & w.mask(),
            ..Self::any(w)
        };
        all.settle(w)
    }

    pub fn with_residue(mut self, w: Width, residue: Residue) -> Option<Self> {
        if residue.divisor == 1 {
            return Some(self);
        }
        if residue.divisor == 0 {
            let n = i64::try_from(residue.rest).ok()?;
            return self.has(w, n).then(|| Self::one(w, n));
        }
        self.residue = self.residue.both(residue)?;
        self.settle(w)
    }

    pub fn few(&self) -> &[i64] {
        &self.few[..self.count as usize]
    }

    pub fn known(&self) -> Option<i64> {
        (self.count == 1).then(|| self.few[0])
    }

    pub fn as_truth(&self) -> Option<bool> {
        self.known().map(|n| n == 1)
    }

    fn fits(&self, w: Width, n: i64) -> bool {
        let bits = n as u64 & w.mask();
        self.lo <= n
            && n <= self.hi
            && bits & self.zeros == 0
            && !bits & self.ones == 0
            && self.residue.holds(n)
    }

    pub fn has(&self, w: Width, n: i64) -> bool {
        self.fits(w, n) && (self.count == 0 || self.few().contains(&n))
    }

    /// Everything that is known about divisibility.
    pub fn residue(&self) -> Residue {
        if let [first, more @ ..] = self.few() {
            let first = Residue::exactly(*first);
            return more
                .iter()
                .fold(first, |all, n| all.either(Residue::exactly(*n)));
        }
        let low = (self.zeros | self.ones).trailing_ones().min(61);
        let low = Residue::new(1 << low, i128::from(self.ones & ((1 << low) - 1)));
        self.residue.both(low).unwrap_or(low)
    }

    /// What follows from the parts for each other, or `None` if no value is left.
    fn settle(mut self, w: Width) -> Option<Self> {
        if self.count > 0 {
            let mut kept = 0;
            for i in 0..self.count as usize {
                let n = self.few[i];
                if self.fits(w, n) {
                    self.few[kept] = n;
                    kept += 1;
                }
            }
            if kept == 0 {
                return None;
            }
            self.count = kept as u8;
            self.few[kept..].fill(0);
            (self.lo, self.hi) = (self.few[0], self.few[kept - 1]);
            (self.zeros, self.ones) = (w.mask(), w.mask());
            for n in &self.few[..kept] {
                self.zeros &= !(*n as u64);
                self.ones &= *n as u64;
            }
            return Some(self);
        }
        for _ in 0..2 {
            if self.zeros & self.ones != 0 {
                return None;
            }
            // The sign bit counts downwards, so it is set for the least number.
            let free = !(self.zeros | self.ones) & w.mask();
            let least = w.signed(self.ones | free & w.sign());
            let most = w.signed(self.ones | free & !w.sign());
            (self.lo, self.hi) = (self.lo.max(least), self.hi.min(most));
            if self.lo > self.hi {
                return None;
            }
            if self.residue.divisor > 1 {
                let Residue { divisor, rest } = self.residue;
                let low = (1u64 << divisor.trailing_zeros().min(63)) - 1;
                self.ones |= rest as u64 & low & w.mask();
                self.zeros |= !(rest as u64) & low & w.mask();
                let lo = i128::from(self.lo) + (rest - i128::from(self.lo)).rem_euclid(divisor);
                let hi = i128::from(self.hi) - (i128::from(self.hi) - rest).rem_euclid(divisor);
                if lo > hi {
                    return None;
                }
                (self.lo, self.hi) = (lo as i64, hi as i64);
            }
            if (self.lo < 0) == (self.hi < 0) {
                let differ = (self.lo ^ self.hi) as u64 & w.mask();
                let same = match differ {
                    0 => w.mask(),
                    _ => !(u64::MAX >> differ.leading_zeros()) & w.mask(),
                };
                self.ones |= self.lo as u64 & same;
                self.zeros |= !self.lo as u64 & same;
            }
        }
        if self.zeros & self.ones != 0 {
            return None;
        }
        self.enumerated(w)
    }

    /// The same with its values one by one, if there are few.
    fn enumerated(self, w: Width) -> Option<Self> {
        let step = self.residue.divisor.max(1);
        let distance = i128::from(self.hi) - i128::from(self.lo);
        let mut values = Vec::new();
        if distance / step < 2 * FEW as i128 {
            let mut n = i128::from(self.lo);
            while n <= i128::from(self.hi) {
                values.push(n as i64);
                n += step;
            }
        } else {
            let free = !(self.zeros | self.ones) & w.mask();
            if free.count_ones() > 3 {
                return Some(self);
            }
            let mut some = free;
            loop {
                values.push(w.signed(self.ones | some));
                if some == 0 {
                    break;
                }
                some = (some - 1) & free;
            }
        }
        values.retain(|n| self.fits(w, *n));
        match values.len() {
            0 => None,
            n if n > FEW => Some(self),
            _ => Self::of(w, &mut values),
        }
    }

    /// The values that both allow.
    pub fn both(&self, other: &Self, w: Width) -> Option<Self> {
        let (a, b) = if self.count > 0 {
            (self, other)
        } else {
            (other, self)
        };
        let mut all = *a;
        (all.lo, all.hi) = (a.lo.max(b.lo), a.hi.min(b.hi));
        all.zeros |= b.zeros;
        all.ones |= b.ones;
        if a.count > 0 {
            let mut kept = 0;
            for n in a.few() {
                if b.has(w, *n) {
                    all.few[kept] = *n;
                    kept += 1;
                }
            }
            if kept == 0 {
                return None;
            }
            all.count = kept as u8;
        } else {
            all.residue = a.residue.both(b.residue)?;
        }
        all.settle(w)
    }

    /// The values that one of them allows.
    pub fn either(&self, other: &Self, w: Width) -> Self {
        if self.count > 0 && other.count > 0 {
            let mut values = [self.few(), other.few()].concat();
            if let Some(all) = Self::of(w, &mut values) {
                return all;
            }
        }
        let all = Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
            zeros: self.zeros & other.zeros,
            ones: self.ones & other.ones,
            residue: self.residue().either(other.residue()),
            few: [0; FEW],
            count: 0,
        };
        all.settle(w).unwrap_or(Self::any(w))
    }

    pub fn without(&self, w: Width, n: i64) -> Option<Self> {
        let mut all = *self;
        if self.count > 0 {
            let mut values = self.few().to_vec();
            values.retain(|m| *m != n);
            return Self::of(w, &mut values);
        }
        if n == all.lo {
            all.lo = n.checked_add(1)?;
        } else if n == all.hi {
            all.hi = n.checked_sub(1)?;
        } else {
            return Some(all);
        }
        all.settle(w)
    }

    /// How many values there are at most, as a power of two.
    pub fn size(&self, w: Width) -> u32 {
        let between = (i128::from(self.hi) - i128::from(self.lo)) as u128;
        let free = !(self.zeros | self.ones) & w.mask();
        (128 - between.leading_zeros()).min(free.count_ones())
    }

    /// A possible value at or after `n`, as far as a few steps find one.
    pub fn near(&self, w: Width, n: i64) -> i64 {
        if self.count > 0 {
            let near = self.few().iter().min_by_key(|m| m.abs_diff(n));
            return near.copied().unwrap_or(n);
        }
        let (known, n) = (self.zeros | self.ones, n.clamp(self.lo, self.hi));
        let mut bits = n as u64 & !self.zeros | self.ones;
        for _ in 0..64 {
            let m = w.signed(bits & w.mask());
            if self.fits(w, m) {
                return m;
            }
            // The next number with the same known bits: the carry runs through them.
            bits = (bits | known).wrapping_add(1) & !self.zeros | self.ones;
        }
        n
    }
}

/// The sum of two words of which some bits are known.
pub fn add_bits(w: Width, a: (u64, u64), b: (u64, u64)) -> (u64, u64) {
    let m = w.mask();
    let most = (!a.0 & m).wrapping_add(!b.0 & m);
    let least = a.1.wrapping_add(b.1);
    let no_carry = !(most ^ a.0 ^ b.0);
    let carry = least ^ a.1 ^ b.1;
    let known = (a.0 | a.1) & (b.0 | b.1) & (no_carry | carry) & m;
    (!most & known, least & known)
}

/// `k` times a word of which some bits are known.
pub fn scale_bits(w: Width, a: (u64, u64), k: u64) -> (u64, u64) {
    let m = w.mask();
    let shift = k.trailing_zeros().min(63);
    let odd = k >> shift;
    let (zeros, ones) = if odd == 1 {
        a
    } else if odd == m >> shift {
        // The negative: all bits turned over, plus one.
        add_bits(w, (a.1, a.0), (m & !1, 1))
    } else {
        let low = (a.0 | a.1).trailing_ones().min(w.0);
        let low = if low == 0 { 0 } else { u64::MAX >> (64 - low) };
        let product = a.1.wrapping_mul(odd);
        (!product & low, product & low)
    };
    let below = (1u64 << shift) - 1;
    ((zeros << shift | below) & m, ones << shift & m)
}

#[cfg(test)]
mod tests {
    use super::super::blast::tests::Rng;
    use super::*;

    /// Divisors up to the largest, where the products no longer fit in a word.
    #[test]
    fn residues_hold_for_the_numbers_they_came_from() {
        let mut r = Rng(0x4E5);
        for _ in 0..500_000 {
            let [n, m, k] = [0; 3].map(|_| match r.below(3) {
                0 => i64::MIN + r.below(9) as i64,
                1 => i64::MAX - r.below(9) as i64,
                _ => r.below(u64::MAX) as i64 >> r.below(64),
            });
            let mut of = |n: i64| {
                let divisor = [0, 1 << r.below(63), 1 + (r.below(1 << 62) >> r.below(60))];
                let divisor = i128::from(divisor[r.below(3) as usize]);
                Residue::new(divisor, i128::from(n))
            };
            let (a, b, c) = (of(n), of(n), of(m));
            assert!(a.both(b).is_some_and(|both| both.holds(n)), "{a:?} {b:?}");
            let either = a.either(c);
            assert!(either.holds(n) && either.holds(m), "{a:?} {c:?}");
            assert!(n.checked_add(m).is_none_or(|sum| a.plus(c).holds(sum)));
            assert!(k <= 0 || a.quotient(k).holds(n.div_euclid(k)));
            if let Some(product) = n.checked_mul(k).filter(|_| k != 0) {
                assert!(a.times(k).holds(product));
                assert!(of(product).divided(k).is_some_and(|a| a.holds(n)));
            }
        }
        // Sums that no word holds, and wide numbers do not either.
        let far = Residue::exactly(i64::MIN).times(i64::MIN);
        assert_eq!(far.plus(far), Residue::ANY);
    }
}
