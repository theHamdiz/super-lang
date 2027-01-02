//! Circuits of IEEE 754 operations, rounded to the nearest number and to an even one from the
//! middle. Every NaN that comes out is the same one.

use super::super::float::Format;
use super::super::sat::Lit;
use super::Blaster;

/// A number taken apart. For a finite one other than zero the highest bit of `sig` is set, and
/// the value is `sig / 2^frac * 2^(exp - bias)`.
struct Parts {
    sign: Lit,
    nan: Lit,
    inf: Lit,
    zero: Lit,
    /// Signed, with room for every sum of two exponents.
    exp: Vec<Lit>,
    sig: Vec<Lit>,
}

impl Blaster<'_> {
    fn format(&self) -> Format {
        Format::of(self.bank.width())
    }

    /// Bits of a signed exponent.
    fn exp_bits(&self) -> usize {
        self.format().exp + 3
    }

    fn small(&self, v: i64, bits: usize) -> Vec<Lit> {
        (0..bits)
            .map(|i| if v >> i & 1 == 1 { self.yes } else { !self.yes })
            .collect()
    }

    fn any(&mut self, bits: &[Lit]) -> Lit {
        bits.iter().fold(!self.yes, |acc, b| self.or(acc, *b))
    }

    fn all(&mut self, bits: &[Lit]) -> Lit {
        bits.iter().fold(self.yes, |acc, b| self.and(acc, *b))
    }

    fn plus(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let no = !self.yes;
        self.adder(a, b, no).0
    }

    /// `a - b`, and whether `a >= b` without signs.
    fn minus(&mut self, a: &[Lit], b: &[Lit]) -> (Vec<Lit>, Lit) {
        let b: Vec<Lit> = b.iter().map(|x| !*x).collect();
        let yes = self.yes;
        self.adder(a, &b, yes)
    }

    /// `bits` with the highest set bit moved to the top, and `exp` lowered by as much.
    fn normalized(&mut self, bits: Vec<Lit>, exp: Vec<Lit>) -> (Vec<Lit>, Vec<Lit>) {
        let (mut bits, mut exp) = (bits, exp);
        let n = bits.len();
        for k in (0..usize::BITS)
            .rev()
            .map(|j| 1usize << j)
            .filter(|k| *k < n)
        {
            let empty = !self.any(&bits[n - k..]);
            let moved = self.shifted_left(&bits, k);
            bits = self.mux_bits(empty, &moved, &bits);
            // Subtracting `empty * k`.
            let step: Vec<Lit> = self
                .small(-(k as i64), exp.len())
                .into_iter()
                .map(|bit| self.and(bit, empty))
                .collect();
            exp = self.plus(&exp, &step);
        }
        (bits, exp)
    }

    /// `bits` moved down by `by` without a sign, and whether a set bit fell out.
    fn moved_down(&mut self, bits: &[Lit], by: &[Lit]) -> (Vec<Lit>, Lit) {
        let n = bits.len();
        let mut bits = bits.to_vec();
        let mut lost = !self.yes;
        for (j, &on) in by.iter().enumerate() {
            let k = if j < 32 { n.min(1 << j) } else { n };
            let out = self.any(&bits[..k]);
            let out = self.and(on, out);
            lost = self.or(lost, out);
            let mut moved = bits[k..].to_vec();
            moved.resize(n, !self.yes);
            bits = self.mux_bits(on, &moved, &bits);
        }
        (bits, lost)
    }

    fn parts(&mut self, bits: &[Lit]) -> Parts {
        let Format { exp, frac } = self.format();
        let (low, high) = (&bits[..frac], &bits[frac..frac + exp]);
        let (some_low, some_high) = (self.any(low), self.any(high));
        let full = self.all(high);
        let mut sig = low.to_vec();
        sig.push(some_high);
        // Numbers without the leading bit have the exponent of the smallest ones with it.
        let mut e = high.to_vec();
        e[0] = self.or(e[0], !some_high);
        e.resize(self.exp_bits(), !self.yes);
        let (sig, exp) = self.normalized(sig, e);
        Parts {
            sign: bits[bits.len() - 1],
            nan: self.and(full, some_low),
            inf: self.and(full, !some_low),
            zero: self.and(!some_high, !some_low),
            exp,
            sig,
        }
    }

    /// The nearest number to `sig / 2^(n - 1) * 2^(exp - bias)`, where the highest of the `n`
    /// bits of `sig` is set, and `more` says that a little more follows.
    fn rounded(&mut self, sign: Lit, exp: &[Lit], sig: &[Lit], more: Lit) -> Vec<Lit> {
        let Format { exp: e, frac } = self.format();
        let n = sig.len();
        // Below the smallest exponent the leading bit is no longer implied.
        let one = self.small(1, exp.len());
        let (down, _) = self.minus(&one, exp);
        let tiny = {
            let some = self.any(exp);
            self.or(exp[exp.len() - 1], !some)
        };
        let down: Vec<Lit> = down[..down.len() - 1]
            .iter()
            .map(|b| self.and(*b, tiny))
            .collect();
        let (sig, lost) = self.moved_down(sig, &down);
        let more = self.or(more, lost);
        let first = n - 1 - frac;
        let rest = self.any(&sig[..first - 1]);
        let rest = self.or(rest, more);
        let odd = self.or(rest, sig[first]);
        let up = self.and(sig[first - 1], odd);
        // As one number, a carry out of the fraction goes on into the exponent.
        let mut whole = sig[first..n - 1].to_vec();
        whole.extend(exp.iter().map(|b| self.and(*b, !tiny)).collect::<Vec<_>>());
        let zero = vec![!self.yes; whole.len()];
        let whole = self.adder(&whole, &zero, up).0;
        let full = self.all(&whole[frac..frac + e]);
        let over = self.any(&whole[frac + e..]);
        let over = self.or(over, full);
        let mut out: Vec<Lit> = whole[..frac].iter().map(|b| self.and(*b, !over)).collect();
        out.extend(
            whole[frac..frac + e]
                .iter()
                .map(|b| self.or(*b, over))
                .collect::<Vec<_>>(),
        );
        out.push(sign);
        out
    }

    /// `finite`, unless the operation gives zero, infinity or no number, in ascending rank.
    fn special(&mut self, finite: Vec<Lit>, sign: Lit, zero: Lit, inf: Lit, nan: Lit) -> Vec<Lit> {
        let Format { exp, frac } = self.format();
        let top = exp + frac;
        let mut out = finite;
        out[top] = {
            let or_sign = self.or(zero, inf);
            let s = self.mux(or_sign, sign, out[top]);
            self.and(s, !nan)
        };
        for (i, bit) in out.iter_mut().enumerate().take(top) {
            let ones = i >= frac;
            let quiet = i + 1 == frac;
            let b = self.and(*bit, !zero);
            let b = if ones {
                self.or(b, inf)
            } else {
                self.and(b, !inf)
            };
            *bit = if ones || quiet {
                self.or(b, nan)
            } else {
                self.and(b, !nan)
            };
        }
        out
    }

    pub(super) fn float_of_int(&mut self, v: &[Lit]) -> Vec<Lit> {
        let sign = v[v.len() - 1];
        let size = self.negate_if(sign, v);
        let zero = !self.any(v);
        let exp = self.format().bias() + v.len() as i64 - 1;
        let exp = self.small(exp, self.exp_bits());
        let (sig, exp) = self.normalized(size, exp);
        let no = !self.yes;
        let out = self.rounded(sign, &exp, &sig, no);
        self.special(out, no, zero, no, no)
    }

    pub(super) fn float_add(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let Format { exp: e, frac } = self.format();
        let top = e + frac;
        // `x` is the larger one, whatever the signs.
        let (_, ordered) = self.minus(&a[..top], &b[..top]);
        let x = self.mux_bits(ordered, a, b);
        let y = self.mux_bits(ordered, b, a);
        let take = |s: &mut Self, v: &[Lit]| {
            let leading = s.any(&v[frac..top]);
            let mut sig = vec![!s.yes; 3];
            sig.extend_from_slice(&v[..frac]);
            sig.push(leading);
            let mut exp = v[frac..top].to_vec();
            exp[0] = s.or(exp[0], !leading);
            (sig, exp)
        };
        let ((mut sx, ex), (sy, ey)) = (take(self, &x), take(self, &y));
        let (apart, _) = self.minus(&ex, &ey);
        let (mut sy, lost) = self.moved_down(&sy, &apart);
        // What fell out only matters as "a little more", also when it is subtracted.
        sy[0] = self.or(sy[0], lost);
        let differ = self.xor(x[top], y[top]);
        sx.push(!self.yes);
        sy.push(!self.yes);
        let sy: Vec<Lit> = sy.iter().map(|b| self.xor(*b, differ)).collect();
        let sum = self.adder(&sx, &sy, differ).0;
        let mut exp = ex.clone();
        exp.resize(self.exp_bits(), !self.yes);
        let one = self.small(1, exp.len());
        let exp = self.plus(&exp, &one);
        let zero = !self.any(&sum);
        let (sig, exp) = self.normalized(sum, exp);
        let no = !self.yes;
        let out = self.rounded(x[top], &exp, &sig, no);
        let (x_full, y_full) = (self.all(&x[frac..top]), self.all(&y[frac..top]));
        let (x_low, y_low) = (self.any(&x[..frac]), self.any(&y[..frac]));
        let (x_nan, y_nan) = (self.and(x_full, x_low), self.and(y_full, y_low));
        let nan = self.or(x_nan, y_nan);
        let both = self.and(x_full, y_full);
        let opposite = self.and(both, differ);
        let nan = self.or(nan, opposite);
        // Numbers that cancel leave a positive zero.
        let sign = {
            let cancelled = self.and(zero, differ);
            self.and(x[top], !cancelled)
        };
        self.special(out, sign, zero, x_full, nan)
    }

    pub(super) fn float_mul(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let (a, b) = (self.parts(a), self.parts(b));
        let sign = self.xor(a.sign, b.sign);
        let n = 2 * a.sig.len();
        let mut acc = vec![!self.yes; n];
        let mut wide = a.sig.clone();
        wide.resize(n, !self.yes);
        for (k, &bit) in b.sig.iter().enumerate() {
            if bit == !self.yes {
                continue;
            }
            let row = self.shifted_left(&wide, k);
            let row: Vec<Lit> = row.into_iter().map(|x| self.and(x, bit)).collect();
            acc = self.plus(&acc, &row);
        }
        // The product of two numbers from 1 to 2 is below 4.
        let exp = self.plus(&a.exp, &b.exp);
        let shift = self.small(1 - self.format().bias(), exp.len());
        let exp = self.plus(&exp, &shift);
        let no = !self.yes;
        let (exp, sig) = self.one_step(exp, acc);
        let out = self.rounded(sign, &exp, &sig, no);
        let (inf, zero) = (self.or(a.inf, b.inf), self.or(a.zero, b.zero));
        let nan = self.or(a.nan, b.nan);
        let neither = self.and(inf, zero);
        let nan = self.or(nan, neither);
        self.special(out, sign, zero, inf, nan)
    }

    pub(super) fn float_div(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let frac = self.format().frac;
        let (a, b) = (self.parts(a), self.parts(b));
        let sign = self.xor(a.sign, b.sign);
        let no = !self.yes;
        let mut rest = a.sig.clone();
        rest.push(no);
        let mut by = b.sig.clone();
        by.push(no);
        let mut quotient = Vec::new();
        for _ in 0..frac + 4 {
            let (less, fits) = self.minus(&rest, &by);
            quotient.push(fits);
            let left = self.mux_bits(fits, &less, &rest);
            rest = self.shifted_left(&left, 1);
        }
        quotient.reverse();
        let more = self.any(&rest);
        let (exp, _) = self.minus(&a.exp, &b.exp);
        let bias = self.small(self.format().bias(), exp.len());
        let exp = self.plus(&exp, &bias);
        let (exp, sig) = self.one_step(exp, quotient);
        let out = self.rounded(sign, &exp, &sig, more);
        let inf = self.or(a.inf, b.zero);
        let zero = self.or(a.zero, b.inf);
        let nan = self.or(a.nan, b.nan);
        // `inf / inf` and `0 / 0`; the other pairs of the two are fine.
        let infs = self.and(a.inf, b.inf);
        let zeros = self.and(a.zero, b.zero);
        let none = self.or(infs, zeros);
        let nan = self.or(nan, none);
        self.special(out, sign, zero, inf, nan)
    }

    /// Moves `sig` up by one if its highest bit is not set.
    fn one_step(&mut self, exp: Vec<Lit>, sig: Vec<Lit>) -> (Vec<Lit>, Vec<Lit>) {
        let top = sig[sig.len() - 1];
        let moved = self.shifted_left(&sig, 1);
        let sig = self.mux_bits(top, &sig, &moved);
        let step = vec![!top; exp.len()];
        (self.plus(&exp, &step), sig)
    }

    /// `a < b`, which is false if one of them is not a number.
    pub(super) fn float_less(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        let top = a.len() - 1;
        let numbers = self.numbers(a, b);
        let (_, at_least) = self.minus(&a[..top], &b[..top]);
        let (_, at_most) = self.minus(&b[..top], &a[..top]);
        let some = {
            let (x, y) = (self.any(&a[..top]), self.any(&b[..top]));
            self.or(x, y)
        };
        // Different signs decide, except between the two zeros.
        let apart = self.and(a[top], some);
        let below = self.mux(a[top], !at_most, !at_least);
        let differ = self.xor(a[top], b[top]);
        let less = self.mux(differ, apart, below);
        self.and(numbers, less)
    }

    pub(super) fn float_equal(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        let numbers = self.numbers(a, b);
        let mut same = self.yes;
        let top = a.len() - 1;
        for (x, y) in a[..top].iter().zip(&b[..top]) {
            let bit = !self.xor(*x, *y);
            same = self.and(same, bit);
        }
        let zero = !self.any(&a[..top]);
        let signs = !self.xor(a[top], b[top]);
        let signs = self.or(signs, zero);
        let same = self.and(same, signs);
        self.and(numbers, same)
    }

    fn numbers(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        let Format { exp, frac } = self.format();
        let mut nan = !self.yes;
        for v in [a, b] {
            let full = self.all(&v[frac..frac + exp]);
            let some = self.any(&v[..frac]);
            let this = self.and(full, some);
            nan = self.or(nan, this);
        }
        !nan
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::bv::{Bank, Term};
    use super::super::Blaster;
    use super::*;

    type Build = fn(&mut Bank, Term, Term) -> Term;

    const OPS: [(&str, Build, bool); 6] = [
        ("add", Bank::float_add, false),
        ("sub", Bank::float_sub, false),
        ("mul", Bank::float_mul, false),
        ("div", Bank::float_div, false),
        ("lt", Bank::float_lt, true),
        ("eq", Bank::float_eq, true),
    ];

    /// The bits of `v` in a circuit whose inputs are all known.
    fn read(b: &Blaster, bits: &[Lit]) -> u64 {
        bits.iter().enumerate().fold(0, |acc, (i, l)| {
            assert!(*l == b.yes || *l == !b.yes, "the gate should be constant");
            acc | u64::from(*l == b.yes) << i
        })
    }

    fn circuit(b: &mut Blaster, op: &str, x: &[Lit], y: &[Lit]) -> u64 {
        let bit = |b: &Blaster, l: Lit| u64::from(l == b.yes);
        match op {
            "add" => {
                let v = b.float_add(x, y);
                read(b, &v)
            }
            "sub" => {
                let mut y = y.to_vec();
                let top = y.len() - 1;
                y[top] = !y[top];
                let v = b.float_add(x, &y);
                read(b, &v)
            }
            "mul" => {
                let v = b.float_mul(x, y);
                read(b, &v)
            }
            "div" => {
                let v = b.float_div(x, y);
                read(b, &v)
            }
            "lt" => {
                let v = b.float_less(x, y);
                bit(b, v)
            }
            _ => {
                let v = b.float_equal(x, y);
                bit(b, v)
            }
        }
    }

    fn agree(width: u32, x: u64, y: u64) {
        let mut bank = Bank::new(width);
        let f = Format::of(width);
        let expected: Vec<u64> = OPS
            .iter()
            .map(|(_, build, _)| {
                let (p, q) = (bank.constant(x as i64), bank.constant(y as i64));
                let t = build(&mut bank, p, q);
                match bank.as_bool(t) {
                    Some(known) => u64::from(known),
                    None => bank.as_const(t).unwrap() as u64 & bank.mask(),
                }
            })
            .collect();
        let mut blaster = Blaster::new(&bank);
        let (p, q) = (blaster.const_bits(x), blaster.const_bits(y));
        for ((op, ..), expected) in OPS.iter().zip(expected) {
            let got = circuit(&mut blaster, op, &p, &q);
            assert_eq!(got, expected, "{} {op} {}", f.decode(x), f.decode(y));
        }
        let of_int = blaster.float_of_int(&p);
        let n = bank.signed(x);
        assert_eq!(read(&blaster, &of_int), f.encode(n as f64), "float of {n}");
    }

    #[test]
    fn small_floats_agree_on_every_pair() {
        for x in 0..256 {
            for y in 0..256 {
                agree(8, x, y);
            }
        }
    }

    #[test]
    fn doubles_agree_with_the_machine() {
        let mut seed = 0x5EED_u64;
        let mut next = move || {
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let z = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let special = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.1,
            1.0 / 3.0,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            -f64::from_bits(1),
            f64::from_bits(0x000F_FFFF_FFFF_FFFF),
            f64::MAX,
            f64::MIN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            9007199254740993.0,
            0.5,
            1.0 + f64::EPSILON,
        ];
        for x in special {
            for y in special {
                agree(64, x.to_bits(), y.to_bits());
            }
        }
        for round in 0..3000 {
            let x = next();
            let y = match round % 4 {
                0 => next(),
                // Close in size, where bits cancel.
                1 => x ^ (next() & 0x803F_0000_0000_FFFF),
                2 => (x & 0x7FF0_0000_0000_0000) | (next() & 0x800F_FFFF_FFFF_FFFF),
                // Products and quotients near the smallest and largest numbers.
                _ => (next() & 0x800F_FFFF_FFFF_FFFF) | ((next() % 60) << 52),
            };
            agree(64, x, y);
        }
    }

    #[test]
    fn half_floats_agree_on_a_sample() {
        let mut seed = 77_u64;
        for _ in 0..20_000 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(99);
            agree(16, seed >> 48, seed >> 32 & 0xFFFF);
        }
    }
}
