//! Texts with numbers in them, as `"{a}, {b}"` makes them.
//!
//! Such a number stays one piece as long as nobody looks at its digits: texts are put together,
//! kept and compared piece by piece. Only what asks for a length or a character takes a number
//! apart, with one path for each sign and count of digits that it can have.

use super::{Exec, Halt, Iter, State, Step, Sym};
use crate::value::Value;
use std::rc::Rc;
use super_frontend::verify::Term;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Piece {
    Char(Term),
    /// The integer as it is written, with a `-` if it is negative.
    Int(Term),
    /// `true` or `false`.
    Bool(Term),
}

impl Piece {
    pub(super) fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

impl Exec<'_, '_> {
    pub(super) fn is_text(s: &Sym) -> bool {
        matches!(s, Sym::Text(_) | Sym::Written(_) | Sym::Conc(Value::Str(_)))
    }

    /// The pieces of a text.
    pub(super) fn pieces(&mut self, s: &Sym) -> Option<Vec<Piece>> {
        match s {
            Sym::Written(pieces) => Some(pieces.to_vec()),
            Sym::Text(chars) => Some(chars.iter().map(|c| Piece::Char(*c)).collect()),
            Sym::Conc(Value::Str(text)) => {
                let chars = text.chars();
                let chars = chars.map(|c| Piece::Char(self.bank.constant(i64::from(c as u32))));
                Some(chars.collect())
            }
            _ => None,
        }
    }

    /// A text of these pieces.
    pub(super) fn text_from(&mut self, pieces: Vec<Piece>) -> Sym {
        let mut out = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let known = match piece {
                Piece::Char(_) => None,
                Piece::Int(t) => self.bank.as_const(t).map(|n| n.to_string()),
                Piece::Bool(t) => self.bank.as_bool(t).map(|b| b.to_string()),
            };
            match known {
                Some(text) => {
                    for c in text.bytes() {
                        out.push(Piece::Char(self.bank.constant(i64::from(c))));
                    }
                }
                None => out.push(piece),
            }
        }
        let char_of = |piece: &Piece| match piece {
            Piece::Char(c) => Some(*c),
            _ => None,
        };
        match out.iter().map(char_of).collect::<Option<Vec<_>>>() {
            Some(chars) => self.settle(Sym::Text(Rc::new(chars))),
            None => Sym::Written(Rc::new(out)),
        }
    }

    /// `a + b`, if that is a text of characters and numbers.
    pub(super) fn joined(&mut self, a: &Sym, b: &Sym) -> Option<Sym> {
        if !Self::is_text(a) && !Self::is_text(b) {
            return None;
        }
        let mut all = Vec::new();
        for part in [a, b] {
            all.extend(self.shown(part, false)?);
        }
        Some(self.text_from(all))
    }

    /// Whether `piece` cannot go on with the digits of a number before it.
    fn ends_number(&mut self, piece: Option<&Piece>) -> bool {
        match piece {
            None | Some(Piece::Bool(_)) => true,
            Some(Piece::Int(_)) => false,
            Some(Piece::Char(c)) => !self.may_be(*c, b'0', b'9'),
        }
    }

    /// Whether `c` can be one of the characters `from..=to`, as far as its range tells.
    pub(super) fn may_be(&mut self, c: Term, from: u8, to: u8) -> bool {
        let (least, most) = self.bank.range(c);
        least <= i64::from(to) && i64::from(from) <= most
    }

    /// The number that known characters at the start of `pieces` write, and how many they are.
    /// `None` inside if they write no number the way `to_str` does. `None` if it is not known.
    fn known_number(&mut self, pieces: &[Piece]) -> Option<(Option<i64>, usize)> {
        let mut text = String::new();
        for (n, piece) in pieces.iter().enumerate() {
            match piece {
                Piece::Char(c) => match self.bank.as_const(*c) {
                    Some(c) if (48..58).contains(&c) || (n == 0 && c == 45) => {
                        text.push(c as u8 as char);
                    }
                    Some(_) => break,
                    None if self.ends_number(Some(piece)) && n > 0 => break,
                    None => return None,
                },
                Piece::Bool(_) => break,
                Piece::Int(_) => return None,
            }
        }
        let number = text.parse::<i64>().ok().filter(|n| n.to_string() == text);
        Some((number, text.len()))
    }

    /// Whether two texts are the same.
    pub(super) fn same_text(&mut self, x: &[Piece], y: &[Piece]) -> Step<Term> {
        let never = self.bank.boolean(false);
        let mut all = self.bank.boolean(true);
        let (mut x, mut y) = (x, y);
        while let ([p, more_x @ ..], [q, more_y @ ..]) = (x, y) {
            let mut skip = 1;
            let same = match (*p, *q) {
                (p, q) if p == q => self.bank.boolean(true),
                (Piece::Char(a), Piece::Char(b)) => self.bank.eq(a, b),
                // One begins with a `t` and the other with an `f`.
                (Piece::Bool(a), Piece::Bool(b)) => self.bank.bool_eq(a, b),
                (Piece::Int(a), Piece::Int(b))
                    if self.ends_number(more_x.first()) && self.ends_number(more_y.first()) =>
                {
                    self.bank.eq(a, b)
                }
                (Piece::Int(_), Piece::Bool(_)) | (Piece::Bool(_), Piece::Int(_)) => never,
                (Piece::Int(_), Piece::Char(c)) | (Piece::Char(c), Piece::Int(_))
                    if !self.may_be(c, b'0', b'9') && !self.may_be(c, b'-', b'-') =>
                {
                    never
                }
                (Piece::Int(t), Piece::Char(_)) | (Piece::Char(_), Piece::Int(t)) => {
                    let first = matches!(p, Piece::Int(_));
                    let (rest, chars) = if first { (more_x, y) } else { (more_y, x) };
                    if !self.ends_number(rest.first()) {
                        return Err(Halt::Spell(Piece::Int(t)));
                    }
                    match self.known_number(chars) {
                        None => return Err(Halt::Spell(Piece::Int(t))),
                        Some((None, _)) => never,
                        Some((Some(n), len)) => {
                            skip = len;
                            let n = self.bank.constant(n);
                            self.bank.eq(t, n)
                        }
                    }
                }
                (n @ (Piece::Bool(_) | Piece::Int(_)), _) | (_, n) => return Err(Halt::Spell(n)),
            };
            all = self.bank.and(all, same);
            if self.bank.as_bool(all) == Some(false) {
                return Ok(never);
            }
            // The number took one piece on its side and `skip` characters on the other.
            let number_first = matches!(p, Piece::Int(_));
            (x, y) = match (skip, number_first) {
                (1, _) => (more_x, more_y),
                (n, true) => (more_x, &y[n..]),
                (n, false) => (&x[n..], more_y),
            };
        }
        // No piece is empty.
        Ok(if x.is_empty() && y.is_empty() {
            all
        } else {
            never
        })
    }

    /// Go on from `s`, where the characters of `piece` are asked for, with one path for each way
    /// to write it.
    pub(super) fn spell(&mut self, s: &State, piece: Piece) -> Vec<State> {
        let ways = self.ways(piece, &s.path);
        let only = ways.len() == 1;
        let mut out = Vec::new();
        for (when, chars) in ways {
            let mut side = s.clone();
            if !side.path.contains(&when) {
                side.path.push(when);
            }
            if only || self.bank.as_bool(when) != Some(false) && self.feasible(&side.path) {
                let chars: Vec<Piece> = chars
                    .into_iter()
                    .map(|c| Piece::Char(self.ascii(c)))
                    .collect();
                self.write_out(&mut side, piece, &chars);
                out.push(side);
            }
        }
        out
    }

    /// Put `chars` in place of `piece` in every value of `s`.
    fn write_out(&mut self, s: &mut State, piece: Piece, chars: &[Piece]) {
        for frame in &mut s.frames {
            for v in &mut frame.locals {
                self.write_in(v, piece, chars);
            }
        }
        for v in &mut s.stack {
            self.write_in(v, piece, chars);
        }
        for iter in &mut s.iters {
            if let Iter::Items { items, .. } = iter
                && items.iter().any(|v| holds(v, piece))
            {
                for v in Rc::make_mut(items) {
                    self.write_in(v, piece, chars);
                }
            }
        }
        if s.globals.values().any(|v| holds(v, piece)) {
            for v in Rc::make_mut(&mut s.globals).values_mut() {
                self.write_in(v, piece, chars);
            }
        }
    }

    fn write_in(&mut self, v: &mut Sym, piece: Piece, chars: &[Piece]) {
        if !holds(v, piece) {
            return;
        }
        match v {
            Sym::Written(pieces) => {
                let all = pieces.iter().flat_map(|p| {
                    if *p == piece {
                        chars.to_vec()
                    } else {
                        vec![*p]
                    }
                });
                let all = all.collect();
                *v = self.text_from(all);
            }
            Sym::Agg(a) => {
                for part in Rc::make_mut(a).fields.values_mut() {
                    self.write_in(part, piece, chars);
                }
                *v = self.settle(v.clone());
            }
            Sym::Array(a) => {
                for item in &mut Rc::make_mut(a).items {
                    self.write_in(item, piece, chars);
                }
                *v = self.settle(v.clone());
            }
            Sym::Closure(_, env) => {
                for part in Rc::make_mut(env) {
                    self.write_in(part, piece, chars);
                }
                *v = self.settle(v.clone());
            }
            Sym::Failed(text) => {
                let mut text = text.as_ref().clone();
                self.write_in(&mut text, piece, chars);
                *v = self.failed(text);
            }
            _ => {}
        }
    }
}

/// Whether `piece` is somewhere in `v`.
fn holds(v: &Sym, piece: Piece) -> bool {
    match v {
        Sym::Written(pieces) => pieces.contains(&piece),
        Sym::Agg(a) => a.fields.values().any(|v| holds(v, piece)),
        Sym::Array(a) => a.items.iter().any(|v| holds(v, piece)),
        Sym::Closure(_, env) => env.iter().any(|v| holds(v, piece)),
        Sym::Failed(text) => holds(text, piece),
        _ => false,
    }
}

/// Whether a text with a number is in `v`. Large values are not searched, and count as such.
pub(super) fn has_written(v: &Sym) -> bool {
    fn search(v: &Sym, left: &mut usize) -> bool {
        if *left == 0 {
            return true;
        }
        *left -= 1;
        match v {
            Sym::Written(_) => true,
            Sym::Agg(a) => a.fields.values().any(|v| search(v, left)),
            Sym::Array(a) => a.items.iter().any(|v| search(v, left)),
            Sym::Failed(text) => search(text, left),
            _ => false,
        }
    }
    search(v, &mut 64)
}
