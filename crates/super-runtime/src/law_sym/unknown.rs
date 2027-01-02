//! Functions that the solver has no model of, and values written as text.
//!
//! What `sys_sin` or `sys_sha256` makes of an input is a new unknown. It is only known that the
//! same arguments give the same result, and a few facts such as that a sine is never above one.
//! What holds for every such function holds for the real one, so a proof is a proof. A
//! counterexample is not one until the VM confirms it.

use super::floats::Float;
use super::texts::Piece;
use super::{AggKind, Exec, Step, Sym};
use crate::traits;
use crate::value::Value;
use std::rc::Rc;
use super_core::names::plain;
use super_core::show::{FNV_OFFSET, FNV_PRIME};
use super_frontend::verify::Term;

/// Earlier calls that a call is compared with.
const MAX_CALLS: usize = 24;

/// A call of such a function.
#[derive(Clone, Debug)]
pub(super) struct Call {
    given: Vec<Piece>,
    result: Vec<Term>,
}

/// What is known of the result of a function of floats.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Range {
    Any,
    /// Never below zero.
    Size,
    /// The square root.
    Root,
    /// From -1 to 1 for finite arguments.
    Wave,
}

fn float_function(name: &str) -> Option<(usize, Range)> {
    Some(match name {
        "sys_sqrt" => (1, Range::Root),
        "sys_exp" => (1, Range::Size),
        "sys_sin" | "sys_cos" => (1, Range::Wave),
        "sys_tanh" => (1, Range::Wave),
        "sys_cosh" => (1, Range::Size),
        "sys_ln" | "sys_log2" | "sys_log10" | "sys_tan" | "sys_cbrt" | "sys_sinh" | "sys_asin"
        | "sys_acos" | "sys_atan" => (1, Range::Any),
        "sys_hypot" => (2, Range::Size),
        "sys_pow" | "sys_atan2" | "sys_fmod" => (2, Range::Any),
        _ => return None,
    })
}

/// Functions of a text or bytes, `sys_hmac_sha256` with a text before it, that write a number of
/// hexadecimal digits.
fn digest(name: &str) -> Option<(usize, usize)> {
    Some(match name {
        "sys_sha256" | "sys_blake3" | "sys_blake2s" | "sys_sha3_256" | "sys_keccak256" => (1, 64),
        "sys_sha512" | "sys_blake2b" | "sys_sha3_512" => (1, 128),
        "sys_hmac_sha256" => (2, 64),
        _ => return None,
    })
}

impl Exec<'_, '_> {
    /// The result of calling `name`, if it is one of these functions.
    pub(super) fn unknown_call(&mut self, name: &str, args: &[Sym]) -> Step<Option<Sym>> {
        if let Some((count, range)) = float_function(name)
            && args.len() == count
        {
            let mut given = Vec::new();
            for arg in args {
                let number = matches!(arg, Sym::Int(_) | Sym::Float(_))
                    || matches!(arg, Sym::Conc(Value::Int(_) | Value::Float(_)));
                if !number {
                    return Ok(None);
                }
                let x = self.to_float(arg)?;
                given.push(self.bits(x));
            }
            let pieces = given.iter().map(|t| Piece::Int(*t)).collect();
            let (result, new) = self.unknown(name, pieces, 1)?;
            if new {
                let fact = self.float_fact(range, given[0], result[0]);
                self.know(&result, fact);
            }
            return Ok(Some(self.float(Float::Bits(result[0]))));
        }
        if let Some((count, digits)) = digest(name)
            && args.len() == count
            && args[..count - 1].iter().all(Self::is_text)
            && (Self::is_text(&args[count - 1]) || self.bytes_of(&args[count - 1]).is_some())
        {
            let mut given = Vec::new();
            for arg in args {
                let pieces = self.byte_pieces(arg);
                // Where one argument ends has to be known. This is no character, so it does not
                // go on with a number before it.
                let len = self.bank.constant(-1 - pieces.len() as i64);
                given.push(Piece::Char(len));
                given.extend(pieces);
            }
            let (result, new) = self.unknown(name, given, digits)?;
            if new {
                let [low, high] = (*b"0f").map(|c| self.bank.constant(i64::from(c)));
                let mut fact = self.bank.boolean(true);
                for c in &result {
                    let (from, to) = (self.bank.sle(low, *c), self.bank.sle(*c, high));
                    let both = self.bank.and(from, to);
                    fact = self.bank.and(fact, both);
                }
                self.know(&result, fact);
            }
            let chars = result.into_iter().map(|c| self.ascii(c)).collect();
            return Ok(Some(Sym::Text(Rc::new(chars))));
        }
        Ok(None)
    }

    /// The UTF-8 bytes of a text, or raw bytes. A text and bytes with the same content are the
    /// same to a digest.
    fn byte_pieces(&mut self, s: &Sym) -> Vec<Piece> {
        if let Some(bytes) = self.bytes_of(s) {
            return bytes.iter().map(|b| Piece::Char(*b)).collect();
        }
        let mut out = Vec::new();
        for piece in self.pieces(s).unwrap_or_default() {
            match piece {
                Piece::Char(c) => out.extend(self.bytes(&[c]).into_iter().map(Piece::Char)),
                other => out.push(other),
            }
        }
        out
    }

    fn float_fact(&mut self, range: Range, x: Term, y: Term) -> Term {
        let [zero, one, least] = [0.0, 1.0, -1.0].map(|f: f64| self.bank.float(f));
        let below = self.bank.float_lt(y, zero);
        let positive = self.bank.not(below);
        match range {
            Range::Any => self.bank.boolean(true),
            Range::Size => positive,
            Range::Root => {
                // A number for every number from zero on, and zero only for zero.
                let (same, none) = (self.bank.float_eq(y, y), self.bank.float_eq(y, zero));
                let (inside, root) = (self.bank.float_lt(zero, x), self.bank.float_eq(x, zero));
                let from = self.bank.or(inside, root);
                let number = self.bank.implies(from, same);
                let zeros = self.bank.bool_eq(none, root);
                let all = self.bank.and(number, zeros);
                self.bank.and(positive, all)
            }
            Range::Wave => {
                let [endless, other] =
                    [f64::INFINITY, f64::NEG_INFINITY].map(|f| self.bank.float(f));
                let (up, down) = (self.bank.float_lt(x, endless), self.bank.float_lt(other, x));
                let finite = self.bank.and(up, down);
                let (over, under) = (self.bank.float_lt(one, y), self.bank.float_lt(y, least));
                let out = self.bank.or(over, under);
                let number = self.bank.float_eq(y, y);
                let within = self.bank.not(out);
                let within = self.bank.and(number, within);
                self.bank.implies(finite, within)
            }
        }
    }

    /// The result of `name` for the arguments `given`, and whether it is new.
    pub(super) fn unknown(
        &mut self,
        name: &str,
        given: Vec<Piece>,
        size: usize,
    ) -> Step<(Vec<Term>, bool)> {
        (self.guess).get_or_insert_with(|| format!("`{name}` is applied to an input"));
        let calls = self.calls.get(name).cloned().unwrap_or_default();
        if let Some(call) = calls.iter().find(|call| call.given == given) {
            return Ok((call.result.clone(), false));
        }
        let result: Vec<Term> = (0..size).map(|_| self.bank.var()).collect();
        let mut facts = self.bank.boolean(true);
        for call in calls.iter().rev().take(MAX_CALLS) {
            // What cannot be compared is not known to be the same, which is no error.
            let Ok(same) = self.same_text(&call.given, &given) else {
                continue;
            };
            let mut equal = self.bank.boolean(true);
            for (x, y) in call.result.iter().zip(&result) {
                let both = self.bank.eq(*x, *y);
                equal = self.bank.and(equal, both);
            }
            let fact = self.bank.implies(same, equal);
            facts = self.bank.and(facts, fact);
        }
        self.know(&result, facts);
        let result_too = result.clone();
        let calls = self.calls.entry(name.to_owned()).or_default();
        calls.push(Call { given, result });
        Ok((result_too, true))
    }

    /// `fact` holds for `unknowns`, whatever the input is.
    fn know(&mut self, unknowns: &[Term], fact: Term) {
        for t in unknowns {
            let before = self.definitions.get(t).copied();
            let all = match before {
                Some(before) => self.bank.and(before, fact),
                None => fact,
            };
            self.definitions.insert(*t, all);
        }
    }

    /// `x` as `display` or, with `quote`, as `debug` writes it. `None` if that is not known.
    pub(super) fn shown(&mut self, x: &Sym, quote: bool) -> Option<Vec<Piece>> {
        if let Some(known) = self.lower(x) {
            let text = match quote {
                true => traits::debug(&known),
                false => traits::display(&known),
            };
            return self.pieces(&Sym::Conc(Value::Str(text.into())));
        }
        let mut out = Vec::new();
        match x {
            Sym::Int(t) => out.push(Piece::Int(*t)),
            Sym::Bool(t) => out.push(Piece::Bool(*t)),
            Sym::Text(_) | Sym::Written(_) => {
                let pieces = self.pieces(x)?;
                if !quote {
                    return Some(pieces);
                }
                for piece in &pieces {
                    // One of these is written as two characters.
                    if let Piece::Char(c) = piece
                        && b"\\\"\n\r\t"
                            .iter()
                            .any(|special| self.may_be(*c, *special, *special))
                    {
                        return None;
                    }
                }
                self.write(&mut out, "\"");
                out.extend(pieces);
                self.write(&mut out, "\"");
            }
            Sym::Array(a) => {
                self.write(&mut out, "[");
                for (i, item) in a.items.iter().enumerate() {
                    if i > 0 {
                        self.write(&mut out, ", ");
                    }
                    out.extend(self.shown(item, true)?);
                }
                self.write(&mut out, "]");
            }
            Sym::Agg(a) => {
                let label = match &a.kind {
                    AggKind::Map => String::new(),
                    AggKind::Struct { label } => plain(label.as_deref().unwrap_or("")).into(),
                    AggKind::Sum { case, .. } => {
                        format!("{}.{}", plain(case.name()), case.variant())
                    }
                };
                self.write(&mut out, &label);
                if a.fields.is_empty() && matches!(a.kind, AggKind::Sum { .. }) {
                    return Some(out);
                }
                self.write(&mut out, "{");
                for (i, (key, part)) in a.fields.iter().enumerate() {
                    if i > 0 {
                        self.write(&mut out, ", ");
                    }
                    self.write(&mut out, &format!("{key}: "));
                    out.extend(self.shown(part, true)?);
                }
                self.write(&mut out, "}");
            }
            _ => return None,
        }
        Some(out)
    }

    fn write(&mut self, out: &mut Vec<Piece>, text: &str) {
        for c in text.chars() {
            out.push(Piece::Char(self.bank.constant(i64::from(c as u32))));
        }
    }

    /// `x.hash()`: FNV-1a of the text. With a number in it, only that equal ones are equal.
    pub(super) fn hashed(&mut self, x: &Sym) -> Step<Option<Sym>> {
        let Some(pieces) = self.shown(x, false) else {
            return Ok(None);
        };
        let chars: Option<Vec<Term>> = pieces
            .iter()
            .map(|p| match p {
                Piece::Char(c) if !self.may_be_wide(*c) => Some(*c),
                _ => None,
            })
            .collect();
        let Some(chars) = chars else {
            return Ok(Some(Sym::Int(self.unknown("hash", pieces, 1)?.0[0])));
        };
        let mut hash = self.bank.constant(FNV_OFFSET as i64);
        let prime = self.bank.constant(FNV_PRIME as i64);
        for c in chars {
            hash = self.bank.bv_xor(hash, c);
            hash = self.bank.mul(hash, prime);
        }
        Ok(Some(Sym::Int(hash)))
    }

    fn may_be_wide(&mut self, c: Term) -> bool {
        let (least, most) = self.bank.range(c);
        least < 0 || most > 127
    }
}
