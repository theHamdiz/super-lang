//! Raw bytes that depend on an input, and the host functions that work on them. They follow
//! `host_sys.rs` and `pq_crypto.rs`.

use super::texts::Piece;
use super::{Array, Exec, MAX_JOINED, State, Step, Storage, Sym, TOO_LONG, stuck};
use crate::value::Value;
use std::rc::Rc;
use super_frontend::verify::Term;

/// Pairs of positions at which parts of two texts are compared.
const MAX_PAIRS: usize = 1_024;
/// Random bytes that are followed one by one.
const MAX_RANDOM: i64 = 1_024;
/// Bytes of which each makes many terms.
const MAX_WORKED: usize = 4_096;
const CRC: i64 = 0xEDB8_8320;

fn few_enough(bytes: &[Term]) -> Step<()> {
    if bytes.len() > MAX_WORKED {
        return stuck("it works on more bytes than can be followed one by one");
    }
    Ok(())
}

impl Exec<'_, '_> {
    pub(super) fn bytes_of(&mut self, s: &Sym) -> Option<Rc<Vec<Term>>> {
        match s {
            Sym::Bytes(bytes) => Some(Rc::clone(bytes)),
            Sym::Conc(Value::Bytes(bytes)) => {
                let bytes = bytes.iter().map(|b| self.bank.constant(i64::from(*b)));
                Some(Rc::new(bytes.collect()))
            }
            _ => None,
        }
    }

    pub(super) fn raw(&self, bytes: Vec<Term>) -> Sym {
        self.settle(Sym::Bytes(Rc::new(bytes)))
    }

    /// The low eight bits.
    pub(super) fn byte(&mut self, t: Term) -> Term {
        if let (0.., ..=255) = self.bank.range(t) {
            return t;
        }
        let mask = self.bank.constant(255);
        self.bank.bv_and(t, mask)
    }

    /// The bytes `lo..hi` of `s`, or as many of them as there are, if the places are known.
    fn known_part(&mut self, s: &Sym, lo: &Sym, hi: &Sym) -> Step<Option<Vec<Term>>> {
        let (lo, hi) = (self.to_int(lo)?, self.to_int(hi)?);
        let (Some(lo), Some(hi)) = (self.bank.as_const(lo), self.bank.as_const(hi)) else {
            return stuck("it reads bytes at a position that depends on an input");
        };
        let Some(data) = self.payload(s)? else {
            return Ok(None);
        };
        let hi = usize::try_from(hi).unwrap_or(0).min(data.len());
        let lo = usize::try_from(lo).unwrap_or(0).min(hi);
        Ok(Some(data[lo..hi].to_vec()))
    }

    /// The bytes of a text, a list of numbers or raw bytes: `payload_bytes`.
    pub(super) fn payload(&mut self, s: &Sym) -> Step<Option<Vec<Term>>> {
        if let Some(bytes) = self.bytes_of(s) {
            return Ok(Some(bytes.to_vec()));
        }
        if let Some(text) = self.as_text(s)? {
            return Ok(Some(self.bytes(&text)));
        }
        let Some(list) = self.as_array(s) else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(list.items.len());
        for item in &list.items {
            let number = match item {
                Sym::Int(t) => *t,
                other => match self.lower(other) {
                    Some(v) => self.bank.constant(v.as_int()),
                    None => return Ok(None),
                },
            };
            out.push(self.byte(number));
        }
        Ok(Some(out))
    }

    fn ints(&self, bytes: Vec<Term>) -> Sym {
        self.settle(Sym::Array(Rc::new(Array {
            storage: Storage::Ints,
            items: bytes.into_iter().map(Sym::Int).collect(),
        })))
    }

    /// Two hexadecimal digits for each byte.
    fn hex_of(&mut self, bytes: &[Term]) -> Step<Sym> {
        few_enough(bytes)?;
        let [four, low, ten, digit, letter] = [4, 15, 10, 48, 87].map(|n| self.bank.constant(n));
        let mut chars = Vec::with_capacity(bytes.len() * 2);
        for b in bytes {
            for half in [self.bank.lshr(*b, four), self.bank.bv_and(*b, low)] {
                let small = self.bank.slt(half, ten);
                let (number, other) = (self.bank.add(half, digit), self.bank.add(half, letter));
                let c = self.bank.ite(small, number, other);
                chars.push(self.ascii(c));
            }
        }
        Ok(self.settle(Sym::Text(Rc::new(chars))))
    }

    /// The value of a hexadecimal digit, and whether it is one.
    fn hex_digit(&mut self, c: Term) -> (Term, Term) {
        let mut value = self.bank.constant(0);
        let mut known = self.bank.boolean(false);
        for (from, to, less) in [(48, 57, 48), (97, 102, 87), (65, 70, 55)] {
            let [from, to, less] = [from, to, less].map(|n| self.bank.constant(n));
            let (low, high) = (self.bank.sle(from, c), self.bank.sle(c, to));
            let here = self.bank.and(low, high);
            let digit = self.bank.sub(c, less);
            value = self.bank.ite(here, digit, value);
            known = self.bank.or(known, here);
        }
        let mask = self.bank.constant(15);
        (self.bank.bv_and(value, mask), known)
    }

    /// `crc32_ieee`
    fn crc32(&mut self, bytes: &[Term]) -> Step<Term> {
        few_enough(bytes)?;
        let [one, poly, all, zero] = [1, CRC, 0xFFFF_FFFF, 0].map(|n| self.bank.constant(n));
        let mut crc = all;
        for b in bytes {
            crc = self.bank.bv_xor(crc, *b);
            for _ in 0..8 {
                let last = self.bank.bv_and(crc, one);
                let even = self.bank.eq(last, zero);
                let half = self.bank.lshr(crc, one);
                let other = self.bank.bv_xor(half, poly);
                crc = self.bank.ite(even, half, other);
            }
        }
        Ok(self.bank.bv_xor(crc, all))
    }

    /// `a[lo..hi] == b[from..to]`, with every bound known only when the program runs.
    fn same_ranges(&mut self, a: &[Term], b: &[Term], bounds: [Term; 4]) -> Step<Term> {
        if (a.len() + 1) * (b.len() + 1) > MAX_PAIRS {
            return stuck("it compares parts of long texts at positions that depend on an input");
        }
        let [lo, hi, from, to] = bounds;
        let mut any = self.bank.boolean(false);
        for x in 0..=a.len() {
            let at = self.bank.constant(x as i64);
            let left = self.bank.eq(lo, at);
            for y in 0..=b.len() {
                let at = self.bank.constant(y as i64);
                let right = self.bank.eq(from, at);
                let mut same = self.bank.and(left, right);
                for n in 0..=(a.len() - x).min(b.len() - y) {
                    if n > 0 {
                        let next = self.bank.eq(a[x + n - 1], b[y + n - 1]);
                        same = self.bank.and(same, next);
                    }
                    let [end, stop] = [x + n, y + n].map(|k| self.bank.constant(k as i64));
                    let (p, q) = (self.bank.eq(hi, end), self.bank.eq(to, stop));
                    let ends = self.bank.and(p, q);
                    let here = self.bank.and(same, ends);
                    any = self.bank.or(any, here);
                }
            }
        }
        Ok(any)
    }

    /// The bytes that a function makes of `given`: unknown ones if `given` depends on an input.
    fn digest(&mut self, name: &str, given: &[Vec<Term>], size: usize) -> Step<Vec<Term>> {
        let known = |t: &Term| self.bank.as_const(*t).map(|n| n as u8);
        let values: Option<Vec<Value>> = given
            .iter()
            .map(|part| {
                Some(Value::from(
                    part.iter().map(known).collect::<Option<Vec<u8>>>()?,
                ))
            })
            .collect();
        if let Some(values) = values {
            let sum = self.pure_host(name, name, values)?;
            let sum = self.lift(sum);
            if let Some(sum) = self.payload(&sum)? {
                return Ok(sum);
            }
        }
        let mut pieces = Vec::new();
        for part in given {
            // Where one argument ends has to be known.
            pieces.push(Piece::Char(self.bank.constant(-1 - part.len() as i64)));
            pieces.extend(part.iter().map(|c| Piece::Char(*c)));
        }
        let (result, _) = self.unknown(name, pieces, size)?;
        Ok(result.into_iter().map(|t| self.byte(t)).collect())
    }

    /// What does not depend on the arguments alone: another run, or another host, may give
    /// another answer. `None` if this is not one of them.
    pub(super) fn call_varying(
        &mut self,
        s: &mut State,
        bare: &str,
        args: &[Sym],
    ) -> Step<Option<Vec<State>>> {
        match (bare, args) {
            // The program may run on a host that has the function and on one that has not.
            ("sys_has", [name]) if Self::is_text(name) => {
                let given = self.pieces(name).unwrap_or_default();
                let (answer, _) = self.unknown(bare, given, 1)?;
                let zero = self.bank.constant(0);
                let no = self.bank.eq(answer[0], zero);
                let yes = self.bank.not(no);
                s.stack.push(Sym::Bool(yes));
                Ok(Some(Vec::new()))
            }
            ("sys_rand_bytes", [n]) => {
                let n = self.to_int(n)?;
                let Some(n) = self.bank.as_const(n).filter(|n| *n <= MAX_RANDOM) else {
                    return Ok(None);
                };
                self.guess.get_or_insert_with(|| bare.to_owned());
                let bytes = (0..n).map(|_| {
                    let t = self.bank.var();
                    self.byte(t)
                });
                let bytes = bytes.collect();
                // The system may be out of entropy.
                let failed = self.bank.bool_var();
                let mut other = s.clone();
                other.path.push(failed);
                let why = "csprng: OS entropy unavailable";
                other.stack.push(Sym::Conc(Value::Error(why.into())));
                s.path.push(self.bank.not(failed));
                let bytes = self.raw(bytes);
                s.stack.push(bytes);
                Ok(Some(vec![other]))
            }
            _ => Ok(None),
        }
    }

    /// Functions of bytes, or `None` if this is not one of them, or not for these arguments.
    pub(super) fn call_bytes(&mut self, bare: &str, args: &[Sym]) -> Step<Option<Sym>> {
        let v = match (bare, args) {
            ("sys_bytes_concat", [a, b]) => {
                let (Some(mut a), Some(b)) = (self.payload(a)?, self.payload(b)?) else {
                    return Ok(None);
                };
                if a.len() + b.len() > MAX_JOINED {
                    return stuck(TOO_LONG);
                }
                a.extend(b);
                self.raw(a)
            }
            ("sys_bytes_find", [hay, needle, from]) => {
                let (Some(hay), Some(needle)) = (self.payload(hay)?, self.payload(needle)?) else {
                    return Ok(None);
                };
                let from = self.to_int(from)?;
                if needle.is_empty() {
                    self.int(-1)
                } else {
                    Sym::Int(self.find(&hay, &needle, from))
                }
            }
            ("sys_bytes_mask", [data, key]) => {
                let Some(data) = self.payload(data)? else {
                    return Ok(None);
                };
                let key = self.to_int(key)?;
                let parts = [24, 16, 8, 0].map(|by| {
                    let by = self.bank.constant(by);
                    let part = self.bank.lshr(key, by);
                    let mask = self.bank.constant(255);
                    self.bank.bv_and(part, mask)
                });
                let data = data.iter().zip(parts.iter().cycle());
                let data = data.map(|(b, k)| self.bank.bv_xor(*b, *k)).collect();
                self.raw(data)
            }
            ("sys_crc32", [data]) => match self.payload(data)? {
                Some(data) => Sym::Int(self.crc32(&data)?),
                None => return Ok(None),
            },
            ("sys_crc32_bytes_range", [data, lo, hi]) => {
                let Some(data) = self.known_part(data, lo, hi)? else {
                    return Ok(None);
                };
                Sym::Int(self.crc32(&data)?)
            }
            ("sys_io_bytes_to_array" | "sys_str_to_bytes", [data]) => match self.payload(data)? {
                Some(data) => self.ints(data),
                None => return Ok(None),
            },
            ("sys_io_array_to_bytes", [data]) => match self.payload(data)? {
                Some(data) => self.raw(data),
                None => return Ok(None),
            },
            ("sys_hex_encode" | "sys_sha2_hex_of", [data]) => match self.payload(data)? {
                Some(data) => self.hex_of(&data)?,
                None => return Ok(None),
            },
            ("sys_sha256_bytes", [data]) => match self.payload(data)? {
                Some(data) => {
                    let sum = self.digest(bare, &[data], 32)?;
                    self.ints(sum)
                }
                None => return Ok(None),
            },
            ("sys_sha256_range", [data, lo, hi]) => {
                let Some(data) = self.known_part(data, lo, hi)? else {
                    return Ok(None);
                };
                let sum = self.digest("sys_sha256_bytes", &[data], 32)?;
                self.raw(sum)
            }
            ("sys_hmac_sha256_bytes", [key, data]) => {
                let (Some(key), Some(data)) = (self.payload(key)?, self.payload(data)?) else {
                    return Ok(None);
                };
                let sum = self.digest(bare, &[key, data], 32)?;
                self.ints(sum)
            }
            ("sys_byte_eq_ranges", [a, lo, hi, b, from, to]) => {
                let (Some(a), Some(b)) = (self.as_text(a)?, self.as_text(b)?) else {
                    return Ok(None);
                };
                let (a, b) = (self.bytes(&a), self.bytes(&b));
                let bounds = [
                    self.to_int(lo)?,
                    self.to_int(hi)?,
                    self.to_int(from)?,
                    self.to_int(to)?,
                ];
                Sym::Bool(self.same_ranges(&a, &b, bounds)?)
            }
            ("__kind", [Sym::Bytes(_)]) => Sym::Conc(Value::Str("bytes".to_owned().into())),
            ("__is_a", [Sym::Bytes(_), _]) => self.boolean(false),
            ("__len" | "len" | "__field_len", [Sym::Bytes(bytes)]) => self.int(bytes.len() as i64),
            ("clone", [bytes @ Sym::Bytes(_)]) => bytes.clone(),
            _ => return Ok(None),
        };
        Ok(Some(v))
    }

    /// `sys_hex_decode`: bytes where all characters are digits, and an error everywhere else.
    pub(super) fn hex_decode(&mut self, s: &mut State, text: &Sym) -> Step<Option<Vec<State>>> {
        let Some(text) = self.as_text(text)? else {
            return Ok(None);
        };
        let text = self.bytes(&text);
        few_enough(&text)?;
        let mut all = self.bank.boolean(text.len().is_multiple_of(2));
        let mut bytes = Vec::with_capacity(text.len() / 2);
        let four = self.bank.constant(4);
        for pair in text.as_chunks::<2>().0 {
            let [(high, a), (low, b)] = pair.map(|c| self.hex_digit(c));
            let both = self.bank.and(a, b);
            all = self.bank.and(all, both);
            let high = self.bank.shl(high, four);
            bytes.push(self.bank.bv_or(high, low));
        }
        let mut out = Vec::new();
        let not = self.bank.not(all);
        let bad = Sym::Conc(Value::Error("bad hex".into()));
        let good = self.raw(bytes);
        for (when, v) in [(all, good), (not, bad)] {
            if self.bank.as_bool(when) == Some(false) {
                continue;
            }
            let mut side = s.clone();
            side.path.push(when);
            if self.feasible(&side.path) {
                side.stack.push(v);
                out.push(side);
            }
        }
        Self::instead(s, out).map(Some)
    }
}
