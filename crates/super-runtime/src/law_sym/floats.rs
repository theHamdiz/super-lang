//! Floats that depend on an input.
//!
//! Most floats in laws are whole numbers or have few digits after the binary point, and sums and
//! products of such numbers are exact as long as they stay below 2^53. Those are tracked as an
//! integer and a scale, so what is claimed about them becomes a question about integers. All other
//! floats are their 64 bits, computed by the circuits of `verify/blast/float.rs`.

use super::{Exec, Halt, Step, Sym, opaque, stuck};
use crate::value::Value;
use std::cmp::Ordering;
use std::time::Duration;
use super_frontend::verify::Term;

/// Integers up to 2^53 from zero have a float of their own.
const EXACT: u32 = 53;
/// Beyond this scale a unit is no ordinary number any more.
const MAX_SCALE: u32 = 1000;
/// Time to ask whether a number is small on this path.
const ASK: Duration = Duration::from_millis(30);

#[derive(Clone, Copy, Debug)]
pub(super) enum Float {
    /// `n / 2^scale`, where `n` is at most 2^53 from zero. If it is zero, `minus` says whether
    /// it is the negative zero; otherwise `minus` means nothing.
    Exact {
        n: Term,
        minus: Term,
        scale: u32,
    },
    Bits(Term),
}

use Float::{Bits, Exact};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rounding {
    Down,
    Up,
    ToZero,
    /// To the nearest whole number, and away from zero from the middle.
    Near,
}

pub(super) fn is_float(s: &Sym) -> bool {
    matches!(s, Sym::Float(_) | Sym::Conc(Value::Float(_)))
}

impl Exec<'_, '_> {
    /// An ordinary value if no input is involved.
    pub(super) fn float(&mut self, f: Float) -> Sym {
        match self.known(f) {
            Some(x) => Sym::Conc(Value::Float(x)),
            None => Sym::Float(f),
        }
    }

    pub(super) fn known(&self, f: Float) -> Option<f64> {
        match f {
            Bits(t) => self.bank.as_float(t),
            Exact { n, minus, scale } => {
                let n = self.bank.as_const(n)?;
                Some(match n {
                    0 if self.bank.as_bool(minus)? => -0.0,
                    _ => n as f64 / 2f64.powi(scale as i32),
                })
            }
        }
    }

    fn exact(&mut self, n: Term, scale: u32) -> Float {
        let minus = self.bank.boolean(false);
        Exact { n, minus, scale }
    }

    fn float_const(&mut self, x: f64) -> Float {
        let bits = x.to_bits();
        let exp = (bits >> 52 & 0x7FF) as i32;
        let leading = u64::from(exp != 0) << 52;
        let size = bits & ((1 << 52) - 1) | leading;
        let zeros = if size == 0 { 0 } else { size.trailing_zeros() };
        // `x` is `size * 2^power`, and `size` is odd.
        let (size, power) = (size >> zeros, exp.max(1) - 1075 + zeros as i32);
        let (n, scale) = match power {
            _ if size == 0 => (0, 0),
            _ if !x.is_finite() => return Bits(self.bank.float(x)),
            0.. if (size as f64) * 2f64.powi(power) <= 2f64.powi(EXACT as i32) => {
                ((size << power) as i64, 0)
            }
            ..0 if power.unsigned_abs() <= MAX_SCALE => (size as i64, power.unsigned_abs()),
            _ => return Bits(self.bank.float(x)),
        };
        let negative = x.is_sign_negative();
        Exact {
            n: self.bank.constant(if negative { -n } else { n }),
            minus: self.bank.boolean(negative),
            scale,
        }
    }

    pub(super) fn float_from(&mut self, n: Term) -> Float {
        if self.within(n, EXACT) {
            self.exact(n, 0)
        } else {
            Bits(self.bank.float_from_int(n))
        }
    }

    /// `Value::as_float`
    pub(super) fn to_float(&mut self, s: &Sym) -> Step<Float> {
        match s {
            Sym::Float(f) => Ok(*f),
            Sym::Conc(v) => Ok(self.float_const(v.as_float())),
            Sym::Opaque(what) => stuck(opaque(what)),
            Sym::Dead => Err(Halt::DeadRead),
            other => {
                let n = self.to_int(other)?;
                Ok(self.float_from(n))
            }
        }
    }

    pub(super) fn bits(&mut self, f: Float) -> Term {
        let (n, minus, scale) = match f {
            Bits(t) => return t,
            Exact { n, minus, scale } => (n, minus, scale),
        };
        let whole = self.bank.float_from_int(n);
        let unit = self.bank.float(2f64.powi(-(scale as i32)));
        let bits = match scale {
            0 => whole,
            _ => self.bank.float_mul(whole, unit),
        };
        let zero = self.bank.constant(0);
        let is_zero = self.bank.eq(n, zero);
        let negative = self.bank.and(is_zero, minus);
        let minus_zero = self.bank.float(-0.0);
        self.bank.ite(negative, minus_zero, bits)
    }

    /// Whether `t` is at most `2^bits` from zero, on this path. `false` if that is not certain.
    fn within(&mut self, t: Term, bits: u32) -> bool {
        let most = 1_i64 << bits;
        let (lo, hi) = self.bank.range(t);
        if -most <= lo && hi <= most {
            return true;
        }
        if lo > most || hi < -most || self.here.is_empty() {
            return false;
        }
        let [least, most] = [-most, most].map(|n| self.bank.constant(n));
        let (below, above) = (self.bank.slt(t, least), self.bank.slt(most, t));
        let outside = self.bank.or(below, above);
        let here = self.here.clone();
        let path = self.conjunction(&here);
        let goal = self.bank.and(path, outside);
        !self.satisfiable(goal, ASK)
    }

    /// Bits that the distance of `t` from zero needs: the least that are quick to find.
    fn size_of(&mut self, t: Term, enough: u32) -> u32 {
        let (lo, hi) = self.bank.range(t);
        let known = 64 - lo.unsigned_abs().max(hi.unsigned_abs()).leading_zeros();
        if known <= enough {
            return known;
        }
        [8, 16, 24, 32, 40, 48]
            .into_iter()
            .take_while(|bits| *bits < known)
            .find(|bits| self.within(t, *bits))
            .unwrap_or(known)
    }

    /// Both numbers as multiples of the same unit.
    fn aligned(&mut self, a: Float, b: Float) -> Option<(Term, Term, u32)> {
        let (Exact { n: x, scale: p, .. }, Exact { n: y, scale: q, .. }) = (a, b) else {
            return None;
        };
        let scale = p.max(q);
        let x = self.scaled(x, scale - p)?;
        let y = self.scaled(y, scale - q)?;
        Some((x, y, scale))
    }

    /// `n * 2^by`, if that is still exact.
    fn scaled(&mut self, n: Term, by: u32) -> Option<Term> {
        if by == 0 || self.bank.as_const(n) == Some(0) {
            return Some(n);
        }
        if by > EXACT || !self.within(n, EXACT - by) {
            return None;
        }
        let factor = self.bank.constant(1 << by);
        Some(self.bank.mul(n, factor))
    }

    fn is_zero(&mut self, n: Term) -> Term {
        let zero = self.bank.constant(0);
        self.bank.eq(n, zero)
    }

    fn below_zero(&mut self, n: Term) -> Term {
        if self.bank.range(n).0 >= 0 {
            return self.bank.boolean(false);
        }
        let zero = self.bank.constant(0);
        self.bank.slt(n, zero)
    }

    pub(super) fn float_neg(&mut self, a: Float) -> Float {
        match a {
            Exact { n, minus, scale } => Exact {
                n: self.bank.neg(n),
                minus: self.bank.not(minus),
                scale,
            },
            Bits(t) => Bits(self.bank.float_neg(t)),
        }
    }

    pub(super) fn float_abs(&mut self, a: Float) -> Float {
        match a {
            Exact { n, scale, .. } => {
                let (below, opposite) = (self.below_zero(n), self.bank.neg(n));
                let n = self.bank.ite(below, opposite, n);
                self.exact(n, scale)
            }
            Bits(t) => Bits(self.bank.float_abs(t)),
        }
    }

    fn float_add(&mut self, a: Float, b: Float) -> Float {
        if let Some((x, y, scale)) = self.aligned(a, b) {
            let sum = self.bank.add(x, y);
            if self.within(sum, EXACT)
                && let (Exact { minus: p, .. }, Exact { minus: q, .. }) = (a, b)
            {
                // Only two negative zeros make another one.
                let both = self.bank.and(p, q);
                let zero = self.is_zero(x);
                let minus = self.bank.and(both, zero);
                return Exact {
                    n: sum,
                    minus,
                    scale,
                };
            }
        }
        let (x, y) = (self.bits(a), self.bits(b));
        Bits(self.bank.float_add(x, y))
    }

    fn float_mul(&mut self, a: Float, b: Float) -> Float {
        if let (
            Exact {
                n: x,
                minus: p,
                scale: j,
            },
            Exact {
                n: y,
                minus: q,
                scale: k,
            },
        ) = (a, b)
            && j + k <= MAX_SCALE
        {
            let size = self.size_of(x, 26);
            if size + self.size_of(y, EXACT.saturating_sub(size)) <= EXACT {
                let sign = |me: &mut Self, n, minus| {
                    let (below, zero) = (me.below_zero(n), me.is_zero(n));
                    let minus = me.bank.and(zero, minus);
                    me.bank.or(below, minus)
                };
                let (s, t) = (sign(self, x, p), sign(self, y, q));
                let same = self.bank.bool_eq(s, t);
                return Exact {
                    n: self.bank.mul(x, y),
                    minus: self.bank.not(same),
                    scale: j + k,
                };
            }
        }
        let (x, y) = (self.bits(a), self.bits(b));
        Bits(self.bank.float_mul(x, y))
    }

    fn float_div(&mut self, a: Float, b: Float) -> Float {
        // By a power of two: a product.
        if let Some(by) = self.known(b)
            && by.is_normal()
            && by.to_bits() << 12 == 0
            && (1.0 / by).is_normal()
        {
            let by = self.float_const(1.0 / by);
            return self.float_mul(a, by);
        }
        let (x, y) = (self.bits(a), self.bits(b));
        Bits(self.bank.float_div(x, y))
    }

    /// `+`, `-`, `*` or `/` where one side is a float, or `None` if it is not for floats that
    /// depend on an input.
    pub(super) fn float_op(&mut self, op: &str, a: &Sym, b: &Sym) -> Step<Option<Sym>> {
        if !(is_float(a) || is_float(b)) || (self.lower(a).is_some() && self.lower(b).is_some()) {
            return Ok(None);
        }
        let number = |s: &Sym| {
            matches!(
                s,
                Sym::Float(_) | Sym::Int(_) | Sym::Bool(_) | Sym::Conc(_) | Sym::Agg(_)
            )
        };
        if !number(a) || !number(b) {
            return Ok(None);
        }
        self.numeric(op, a, b)?;
        let (x, y) = (self.to_float(a)?, self.to_float(b)?);
        let v = match op {
            "+" => self.float_add(x, y),
            "-" => {
                let y = self.float_neg(y);
                self.float_add(x, y)
            }
            "*" => self.float_mul(x, y),
            "/" => self.float_div(x, y),
            _ => {
                return stuck(format!(
                    "it computes `{op}` of floats that depend on an input"
                ));
            }
        };
        Ok(Some(self.float(v)))
    }

    /// The comparison that `holds` stands for. It is false if one side is not a number.
    pub(super) fn float_order(&mut self, a: Float, b: Float, holds: fn(Ordering) -> bool) -> Term {
        let (less, same, more) = match self.aligned(a, b) {
            Some((x, y, _)) => (self.bank.slt(x, y), self.bank.eq(x, y), self.bank.slt(y, x)),
            None => {
                let (x, y) = (self.bits(a), self.bits(b));
                let less = self.bank.float_lt(x, y);
                (less, self.bank.float_eq(x, y), self.bank.float_lt(y, x))
            }
        };
        let mut any = self.bank.boolean(false);
        for (case, order) in [
            (less, Ordering::Less),
            (same, Ordering::Equal),
            (more, Ordering::Greater),
        ] {
            if holds(order) {
                any = self.bank.or(any, case);
            }
        }
        any
    }

    /// `==`, or with `close` what `assert_eq` accepts: less than 1e-9 apart.
    pub(super) fn float_same(&mut self, a: Float, b: Float, close: bool) -> Term {
        let same = self.float_order(a, b, Ordering::is_eq);
        if !close || self.bank.as_bool(same) == Some(true) {
            return same;
        }
        let limit = 1e-9_f64;
        if let Some((x, y, scale)) = self.aligned(a, b)
            && scale <= 80
        {
            // The distance is a multiple of the unit, and `limit` is none.
            let units = (limit * 2f64.powi(scale as i32)).ceil() - 1.0;
            let units = self.bank.constant((units as i64).min(1 << 60));
            let apart = self.bank.sub(x, y);
            let least = self.bank.neg(units);
            let (low, high) = (self.bank.sle(least, apart), self.bank.sle(apart, units));
            return self.bank.and(low, high);
        }
        let opposite = self.float_neg(b);
        let apart = self.float_add(a, opposite);
        let apart = self.float_abs(apart);
        let limit = self.float_const(limit);
        let near = self.float_order(apart, limit, Ordering::is_lt);
        self.bank.or(same, near)
    }

    /// `f as i64`
    pub(super) fn float_to_int(&mut self, f: Float) -> Step<Term> {
        match f {
            Exact { n, scale: 0, .. } => Ok(n),
            // Less than one.
            Exact { scale: 54.., .. } => Ok(self.bank.constant(0)),
            Exact { n, scale, .. } => {
                let unit = self.bank.constant(1 << scale);
                Ok(self.bank.sdiv(n, unit))
            }
            Bits(x) => Ok(self.bits_to_int(x)),
        }
    }

    /// The power of two that the leading digit of the float `x` stands for, from -1023 to 1024.
    fn power(&mut self, x: Term) -> Term {
        let [by, field, bias] = [52, 0x7FF, 1023].map(|n| self.bank.constant(n));
        let exp = self.bank.lshr(x, by);
        let exp = self.bank.bv_and(exp, field);
        self.bank.sub(exp, bias)
    }

    /// `x as i64`: NaN gives 0, and what is too large the nearest integer there is.
    fn bits_to_int(&mut self, x: Term) -> Term {
        let power = self.power(x);
        let [zero, digits, leading, whole, most] =
            [0, (1 << 52) - 1, 1 << 52, 52, 63].map(|n| self.bank.constant(n));
        let size = self.bank.bv_and(x, digits);
        let size = self.bank.bv_or(size, leading);
        let (down, up) = (self.bank.sub(whole, power), self.bank.sub(power, whole));
        let (cut, grown) = (self.bank.lshr(size, down), self.bank.shl(size, up));
        let small = self.bank.sle(power, whole);
        let size = self.bank.ite(small, cut, grown);
        let less_than_one = self.bank.slt(power, zero);
        let size = self.bank.ite(less_than_one, zero, size);
        let negative = self.bank.slt(x, zero);
        let opposite = self.bank.neg(size);
        let n = self.bank.ite(negative, opposite, size);
        let [low, high] = [i64::MIN, i64::MAX].map(|n| self.bank.constant(n));
        let end = self.bank.ite(negative, low, high);
        let fits = self.bank.slt(power, most);
        let n = self.bank.ite(fits, n, end);
        let number = self.bank.float_eq(x, x);
        self.bank.ite(number, n, zero)
    }

    fn bits_round(&mut self, x: Term, how: Rounding) -> Term {
        let power = self.power(x);
        let [zero, sign, digits, last] =
            [0, i64::MIN, (1 << 52) - 1, 52].map(|n| self.bank.constant(n));
        let nothing = self.bank.bv_and(x, sign);
        let less_than_one = self.bank.slt(power, zero);
        // From 2^52 on every float is whole. So are, in this sense, NaN and the infinities.
        let whole = self.bank.sle(last, power);
        let fraction = self.bank.lshr(digits, power);
        let keep = self.bank.bv_not(fraction);
        let cut = |me: &mut Self, from: Term, small: Term| {
            let cut = me.bank.bv_and(from, keep);
            let cut = me.bank.ite(less_than_one, small, cut);
            me.bank.ite(whole, x, cut)
        };
        if how == Rounding::Near {
            let [half, least, one] =
                [1 << 51, -1, 1.0f64.to_bits() as i64].map(|n| self.bank.constant(n));
            // A carry goes on into the exponent, as it should.
            let half = self.bank.lshr(half, power);
            let more = self.bank.add(x, half);
            let one = self.bank.bv_or(nothing, one);
            let at_least_half = self.bank.eq(power, least);
            let small = self.bank.ite(at_least_half, one, nothing);
            return cut(self, more, small);
        }
        let towards_zero = cut(self, x, nothing);
        let (step, beyond) = match how {
            Rounding::Down => (-1.0, self.bank.float_lt(x, towards_zero)),
            Rounding::Up => (1.0, self.bank.float_lt(towards_zero, x)),
            _ => return towards_zero,
        };
        let step = self.bank.float(step);
        let next = self.bank.float_add(towards_zero, step);
        self.bank.ite(beyond, next, towards_zero)
    }

    pub(super) fn float_round(&mut self, f: Float, how: Rounding) -> Step<Float> {
        let (n, minus, scale) = match f {
            Exact { scale: 0, .. } => return Ok(f),
            Exact { n, minus, scale } if scale <= 60 => (n, minus, scale),
            _ => {
                let x = self.bits(f);
                return Ok(Bits(self.bits_round(x, how)));
            }
        };
        let below = self.below_zero(n);
        let by = self.bank.constant(i64::from(scale));
        let whole = match how {
            Rounding::Down => self.bank.ashr(n, by),
            Rounding::Up => {
                let up = self.bank.constant((1 << scale) - 1);
                let n = self.bank.add(n, up);
                self.bank.ashr(n, by)
            }
            Rounding::ToZero => {
                let unit = self.bank.constant(1 << scale);
                self.bank.sdiv(n, unit)
            }
            Rounding::Near => {
                let half = self.bank.constant(1 << (scale - 1));
                let opposite = self.bank.neg(n);
                let size = self.bank.ite(below, opposite, n);
                let size = self.bank.add(size, half);
                let size = self.bank.ashr(size, by);
                let opposite = self.bank.neg(size);
                self.bank.ite(below, opposite, size)
            }
        };
        // `ceil(-0.5)` is the negative zero.
        let zero = self.is_zero(n);
        let minus = self.bank.and(zero, minus);
        Ok(Exact {
            n: whole,
            minus: self.bank.or(below, minus),
            scale: 0,
        })
    }

    /// `if c { a } else { b }`
    pub(super) fn float_pick(&mut self, c: Term, a: &Sym, b: &Sym) -> Option<Sym> {
        let (Ok(x), Ok(y)) = (self.to_float(a), self.to_float(b)) else {
            return None;
        };
        self.here.clear();
        if let Some((n, m, scale)) = self.aligned(x, y)
            && let (Exact { minus: p, .. }, Exact { minus: q, .. }) = (x, y)
        {
            let f = Exact {
                n: self.bank.ite(c, n, m),
                minus: self.bank.ite(c, p, q),
                scale,
            };
            return Some(self.float(f));
        }
        // Two known numbers are better kept apart than mixed bit by bit.
        if self.known(x).is_some() && self.known(y).is_some() {
            return None;
        }
        let (x, y) = (self.bits(x), self.bits(y));
        Some(Sym::Float(Bits(self.bank.ite(c, x, y))))
    }

    /// Functions of the host for floats, or `None` if this is not one of them.
    pub(super) fn call_float(&mut self, bare: &str, args: &[Sym]) -> Step<Option<Sym>> {
        let number = |s: &Sym| matches!(s, Sym::Float(_) | Sym::Int(_) | Sym::Bool(_));
        let v = match (bare, args) {
            ("sys_to_float", [x]) if number(x) => self.to_float(x)?,
            ("sys_to_int", [x]) if number(x) => {
                let n = self.to_int(x)?;
                return Ok(Some(Sym::Int(n)));
            }
            ("sys_abs", [x]) if number(x) => {
                let x = self.to_float(x)?;
                self.float_abs(x)
            }
            ("abs" | "__abs", [Sym::Float(x)]) => self.float_abs(*x),
            ("sys_floor" | "sys_ceil" | "sys_trunc" | "sys_round", [x]) if number(x) => {
                let x = self.to_float(x)?;
                let how = match bare {
                    "sys_floor" => Rounding::Down,
                    "sys_ceil" => Rounding::Up,
                    "sys_trunc" => Rounding::ToZero,
                    _ => Rounding::Near,
                };
                self.float_round(x, how)?
            }
            ("round", [x, places]) if number(x) => {
                let Some(places) = self.lower(places) else {
                    return Ok(None);
                };
                let factor = self.float_const(10f64.powi(places.as_int() as i32));
                let x = self.to_float(x)?;
                let x = self.float_mul(x, factor);
                let x = self.float_round(x, Rounding::Near)?;
                self.float_div(x, factor)
            }
            ("cmp", [x, y, ..]) if is_float(x) || is_float(y) => {
                let (x, y) = (self.to_float(x)?, self.to_float(y)?);
                let less = self.float_order(x, y, Ordering::is_lt);
                let more = self.float_order(x, y, Ordering::is_gt);
                let [neg, zero, one] = [-1, 0, 1].map(|n| self.bank.constant(n));
                let rest = self.bank.ite(more, one, zero);
                return Ok(Some(Sym::Int(self.bank.ite(less, neg, rest))));
            }
            ("__kind", [Sym::Float(_)]) => {
                return Ok(Some(Sym::Conc(Value::Str("f64".to_owned().into()))));
            }
            ("clone", [x @ Sym::Float(_)]) => return Ok(Some(x.clone())),
            _ => return Ok(None),
        };
        Ok(Some(self.float(v)))
    }
}
