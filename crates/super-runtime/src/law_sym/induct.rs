//! Loops with any number of rounds, by induction.
//!
//! A loop says with `#invariant(…)` what holds whenever a round gets there. That is shown for the
//! first round. Then everything that the loop changes gets a new unknown in place of its value,
//! and of these it is only known what the loop has said: from there on, the state stands for any
//! round. What leaves the loop goes on. What comes back to the same place has to keep the promise
//! once more, and ends there, as all that follows was done already. `#decreases(…)` shows that
//! this happens a limited number of times.
//!
//! What a loop changes is not worked out from its code but found by running it: if a value is
//! another one when a round comes back, it is put on a list and all starts again. So nothing that
//! is missing on the list can go unnoticed.

use super::floats::{Float, is_float};
use super::values::unobserved;
use super::{Array, Exec, Halt, Iter, Rc, State, Step, Sym, identical, stuck};
use crate::bytecode::Op;
use crate::value::Value;
use crate::vm::is_pure_host_fn;
use std::collections::{BTreeSet, HashMap};
use super_core::SymId;
use super_core::names::plain;
use super_frontend::verify::{Explore, Term};

const SHAPE: &str = "a loop with `#invariant` changes the kind or the length of a value";
const NO_END: &str = "say with `#decreases(…)` what becomes less in every round of the loop";
/// What a model of such a state is worth.
const NOT_ENOUGH: &str = "what a loop says about its rounds does not show it";

/// Something that keeps a value from one round to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Place {
    /// Counted from the innermost function.
    Local(usize, usize),
    /// An iterator, from the innermost.
    Iter(usize),
    Global(SymId),
}

/// How a number moves with the one that counts the rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Follows {
    /// It is the number that the iterator gave last.
    Given,
    /// It is the position of that.
    Position,
    /// It is the counter of the loop.
    Counter,
    Nothing,
}

impl Follows {
    const fn next(self) -> Self {
        match self {
            Self::Given => Self::Position,
            Self::Position => Self::Counter,
            Self::Counter | Self::Nothing => Self::Nothing,
        }
    }
}

/// The way to a part of a value: which field or element of it, which one of that, and so on.
type Path = Vec<usize>;

/// What the rounds of a loop do to a value.
#[derive(Clone, Debug)]
pub(super) struct Change {
    follows: Follows,
    /// All that may be another one in another round.
    parts: BTreeSet<Path>,
}

/// Claims that are being evaluated. One may call a function with claims of its own.
#[derive(Clone, Debug)]
pub(super) struct Claims {
    /// The first of them.
    start: usize,
    /// How many functions had been entered.
    depth: usize,
    /// What `#decreases` says.
    measure: Option<Term>,
    /// The locals before. Claims change none, but forget those that they do not need.
    locals: Rc<Vec<Sym>>,
    purpose: Purpose,
}

#[derive(Clone, Debug)]
enum Purpose {
    /// They have to hold, maybe because a round came back to the cut.
    Show(Option<Rc<Cut>>),
    /// They hold in any round. A state that is at none of these instructions is no round.
    Suppose(Rc<Begun>, (usize, usize)),
}

impl Claims {
    /// Whether two states are evaluating the same claims for the same reason.
    pub fn alike(&self, other: &Self) -> bool {
        self.start == other.start
            && self.depth == other.depth
            && self.measure == other.measure
            && Rc::ptr_eq(&self.locals, &other.locals)
            && match (&self.purpose, &other.purpose) {
                (Purpose::Show(None), Purpose::Show(None)) => true,
                (Purpose::Show(Some(x)), Purpose::Show(Some(y))) => Rc::ptr_eq(x, y),
                (Purpose::Suppose(x, _), Purpose::Suppose(y, _)) => Rc::ptr_eq(x, y),
                _ => false,
            }
    }
}

/// A place in a loop with a state that stands for all of its rounds.
#[derive(Debug)]
pub(super) struct Cut {
    start: usize,
    /// First and last instruction of the loop.
    within: (usize, usize),
    /// How many functions had been entered.
    depth: usize,
    state: State,
    measure: Option<Term>,
    begun: Rc<Begun>,
}

/// What a loop was like before its first round.
#[derive(Debug, Default)]
struct Begun {
    /// From where the round is looked at: the beginning of the loop, if nothing changes on the
    /// way from there to the claims, or else the first claim.
    from: usize,
    counter: Option<Counter>,
    /// The next number of each range that it goes over, and how many there were.
    iters: HashMap<usize, (Term, Term)>,
    follows: Vec<(Place, Follows)>,
}

/// The local that a `for` over numbers counts with, and its value in the first round.
#[derive(Clone, Copy, Debug)]
struct Counter {
    slot: u16,
    limit: u16,
    first: Term,
}

/// The number that an iterator gives next, the one at which it ends, and how many it gave.
type Range = (Term, Term, Term);

fn range(state: &State, at: usize) -> Option<Range> {
    match state.iters.get(at) {
        Some(Iter::Range { cur, end, index }) => Some((*cur, *end, *index)),
        _ => None,
    }
}

impl Exec<'_, '_> {
    pub(super) fn claims_begin(&mut self, s: &mut State, at: usize) {
        let depth = s.frames.len();
        if s.claims.last().is_some_and(|c| c.depth == depth) {
            return;
        }
        let again = (s.cuts.iter()).rfind(|cut| cut.start == at && cut.depth == depth);
        s.claims.push(Claims {
            start: at,
            depth,
            measure: None,
            locals: Rc::new(s.frames.last().map_or(Vec::new(), |f| f.locals.clone())),
            purpose: Purpose::Show(again.cloned()),
        });
    }

    pub(super) fn invariant(&mut self, s: &mut State, text: &str) -> Step<()> {
        let claim = self.pop(s)?;
        let claim = self.to_bool(&claim)?;
        if let Some(Claims {
            purpose: Purpose::Show(again),
            ..
        }) = s.claims.last()
        {
            let when = match again {
                Some(_) => "may be false after a round",
                None => "is false",
            };
            self.require(s, claim, Some(format!("`#{text}` {when}")), None);
        }
        self.assume(s, claim)
    }

    pub(super) fn decreases(&mut self, s: &mut State) -> Step<()> {
        let value = self.pop(s)?;
        let value = self.to_int(&value)?;
        let Some(claims) = s.claims.last_mut() else {
            return Ok(());
        };
        if claims.measure.replace(value).is_some() {
            return stuck("a loop has more than one `#decreases`");
        }
        if let Purpose::Show(Some(cut)) = &claims.purpose
            && let Some(before) = cut.measure
        {
            let zero = self.bank.constant(0);
            let (least, less) = (self.bank.sle(zero, value), self.bank.slt(value, before));
            let claim = self.bank.and(least, less);
            let message = "`#decreases(…)` may not become less in every round";
            self.require(s, claim, Some(message.into()), None);
        }
        Ok(())
    }

    /// After the last claim: decide what comes next. `at` is the position of the instruction.
    pub(super) fn claims_end(&mut self, s: &mut State, at: usize) -> Step<()> {
        if matches!(self.program.chunk.ops.get(at + 1), Some(Op::ClaimBegin)) {
            return Ok(());
        }
        let Some(claims) = s.claims.pop().filter(|c| c.depth == s.frames.len()) else {
            return stuck("internal error: claims end that did not begin");
        };
        if self.how != Explore::Rounds {
            return Ok(());
        }
        if let Some(frame) = s.frames.last_mut() {
            frame.locals.clone_from(&claims.locals);
        }
        match claims.purpose {
            Purpose::Show(None) => self.any_round(s, claims.start, at),
            Purpose::Show(Some(cut)) => {
                let less = claims.measure.is_some() && cut.measure.is_some();
                self.comes_back(s, &cut, less)
            }
            Purpose::Suppose(begun, _) => self.cut_here(s, claims.start, claims.measure, begun),
        }
    }

    /// The innermost loop around `at`.
    fn loop_around(&self, at: usize) -> Option<(usize, usize)> {
        let around = |(from, to): &&(usize, usize)| (*from..=*to).contains(&at);
        self.loops.iter().rfind(around).copied()
    }

    /// The counter of the loop, if it has one and nothing else does.
    fn counter(&self, s: &State, within: (usize, usize)) -> Option<Counter> {
        let Op::LoopStep { counter, limit, .. } = self.program.chunk.ops[within.1] else {
            return None;
        };
        let Sym::Int(first) = self.local(s, counter) else {
            return None;
        };
        Some(Counter {
            slot: counter,
            limit,
            first,
        })
    }

    /// Whether a round that is not one can end here: `s` stands for one that gets to the claims.
    pub(super) fn is_no_round(s: &State) -> bool {
        let Some(claims) = s.claims.last().filter(|c| c.depth == s.frames.len()) else {
            return false;
        };
        matches!(claims.purpose, Purpose::Suppose(_, (from, to)) if !(from..=to).contains(&s.ip))
    }

    /// Whether `s` goes again, for any round, through what was shown to work for all of them when
    /// they came there.
    pub(super) fn is_supposed(s: &State) -> bool {
        (s.claims.iter()).any(|claims| matches!(claims.purpose, Purpose::Suppose(..)))
    }

    /// Whether these instructions only look at values. Then whoever has come through them would
    /// take the same way again.
    fn only_looks(&self, code: std::ops::Range<usize>) -> bool {
        let chunk = self.program.chunk;
        code.clone().all(|at| match &chunk.ops[at] {
            Op::LoadConst(_)
            | Op::LoadLocal(_)
            | Op::LoadGlobal(_)
            | Op::Add
            | Op::Sub
            | Op::Mul
            | Op::Div
            | Op::Rem
            | Op::AddImm(_)
            | Op::SubImm(_)
            | Op::MulImm(_)
            | Op::BitAnd
            | Op::BitOr
            | Op::BitXor
            | Op::BitNot
            | Op::Shl
            | Op::Shr
            | Op::UShr
            | Op::Neg
            | Op::ToFloat
            | Op::Not
            | Op::Eq
            | Op::Ne
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge
            | Op::And
            | Op::OrLog
            | Op::GetField(_)
            | Op::IndexGet
            | Op::LoadSliceUnchecked
            | Op::Pop
            | Op::Dup
            | Op::Nop => true,
            Op::Jump(to)
            | Op::JumpIfFalse(to)
            | Op::JumpIfTrue(to)
            | Op::JumpIfLt(to)
            | Op::JumpIfGe(to)
            | Op::JumpIfEq(to)
            | Op::JumpIfNe(to) => *to as usize > at,
            Op::CallHost(name, _) => is_pure_host_fn(&plain(self.program.interner.resolve(*name))),
            Op::Call(f, _) => unobserved(chunk, self.program.interner, *f),
            _ => false,
        })
    }

    /// The first round keeps the promise. Turn it into any round. `end` is the last claim.
    fn any_round(&mut self, s: &mut State, start: usize, end: usize) -> Step<()> {
        let Some(within) = self.loop_around(start) else {
            // No round comes back here.
            return Ok(());
        };
        let from = match self.only_looks(within.0..start) {
            true => within.0,
            false => start,
        };
        self.cut = true;
        self.guess.get_or_insert_with(|| NOT_ENOUGH.to_owned());
        self.forget_dead(s, from);
        let counter = self.counter(s, within);
        let changing = self.changing.get(&start).cloned().unwrap_or_default();
        // The counters first, as others may go along with them.
        let mut iters = HashMap::new();
        for place in changing.keys() {
            let Place::Iter(up) = *place else { continue };
            let Some(at) = s.iters.len().checked_sub(up + 1) else {
                return stuck(SHAPE);
            };
            let Some((cur, end, index)) = range(s, at) else {
                return stuck("a loop with `#invariant` goes over something other than a range");
            };
            let inside = self.bank.sle(cur, end);
            self.require(
                s,
                inside,
                Some("a range ends before it begins".into()),
                None,
            );
            iters.insert(at, (cur, index));
            let next = self.bank.var();
            let past = self.bank.sub(next, cur);
            let count = self.bank.add(index, past);
            s.iters[at] = Iter::Range {
                cur: next,
                end,
                index: count,
            };
            let (from, to) = (self.bank.sle(cur, next), self.bank.sle(next, end));
            self.assume(s, from)?;
            self.assume(s, to)?;
        }
        let counts = counter.filter(|c| changing.contains_key(&Place::Local(0, c.slot.into())));
        if let Some(counter) = counts {
            self.counts(s, counter)?;
            let next = Sym::Int(self.bank.var());
            self.set_local(s, counter.slot, next);
        }
        let innermost = s.iters.len().checked_sub(1).and_then(|at| iters.get(&at));
        let innermost = innermost.copied();
        let mut follows = Vec::new();
        for (place, change) in &changing {
            match *place {
                Place::Iter(_) => {}
                Place::Local(0, slot) if counts.is_some_and(|c| usize::from(c.slot) == slot) => {}
                Place::Local(up, slot) => {
                    let Some(frame) = s.frames.len().checked_sub(up + 1) else {
                        return stuck(SHAPE);
                    };
                    let Some(old) = s.frames[frame].locals.get(slot).cloned() else {
                        return stuck(SHAPE);
                    };
                    let mut how = change.follows;
                    let new = loop {
                        if how == Follows::Nothing {
                            break self.unknown_parts(&old, &change.parts, &mut Vec::new())?;
                        }
                        let anchor = self.anchor(s, how, counts);
                        let was = match how {
                            Follows::Given => innermost.map(|(cur, _)| self.before(cur)),
                            Follows::Position => innermost.map(|(_, n)| self.before(n)),
                            _ => counts.map(|c| c.first),
                        };
                        if let (Sym::Int(old), Some(was), Some(now)) = (&old, was, anchor)
                            && *old == was
                        {
                            break Sym::Int(now);
                        }
                        how = how.next();
                    };
                    if how != Follows::Nothing {
                        follows.push((*place, how));
                    }
                    s.frames[frame].locals[slot] = new;
                }
                Place::Global(name) => {
                    let old = s.globals.get(&name).cloned().unwrap_or(super::NULL);
                    let new = self.unknown_parts(&old, &change.parts, &mut Vec::new())?;
                    Rc::make_mut(&mut s.globals).insert(name, new);
                }
            }
        }
        if let Some(counter) = counts {
            let below = self.counted(s, counter)?;
            self.assume(s, below)?;
        }
        // What is known of the round is said by the same code, for the new values: the condition
        // of the loop and the claims.
        s.claims.push(Claims {
            start,
            depth: s.frames.len(),
            measure: None,
            locals: Rc::new(s.frames.last().map_or(Vec::new(), |f| f.locals.clone())),
            purpose: Purpose::Suppose(
                Rc::new(Begun {
                    from,
                    counter: counts,
                    iters,
                    follows,
                }),
                (from, end),
            ),
        });
        s.ip = from;
        Ok(())
    }

    /// The loop begins with a number that is below its limit.
    fn counts(&mut self, s: &State, counter: Counter) -> Step<()> {
        let below = self.counted(s, counter)?;
        let message = "a loop begins after its end";
        self.require(s, below, Some(message.into()), None);
        Ok(())
    }

    /// The counter is where the loop began or after it, and before the limit.
    fn counted(&mut self, s: &State, counter: Counter) -> Step<Term> {
        let (now, limit) = (self.local(s, counter.slot), self.local(s, counter.limit));
        let (now, limit) = (self.to_int(&now)?, self.to_int(&limit)?);
        let from = self.bank.sle(counter.first, now);
        let below = self.bank.slt(now, limit);
        Ok(self.bank.and(from, below))
    }

    fn before(&mut self, t: Term) -> Term {
        let one = self.bank.constant(1);
        self.bank.sub(t, one)
    }

    /// The number that `how` stands for, in this state.
    fn anchor(&mut self, s: &State, how: Follows, counter: Option<Counter>) -> Option<Term> {
        let last = s.iters.len().checked_sub(1);
        match how {
            Follows::Given => {
                let (cur, ..) = range(s, last?)?;
                Some(self.before(cur))
            }
            Follows::Position => {
                let (_, _, index) = range(s, last?)?;
                Some(self.before(index))
            }
            Follows::Counter => match self.local(s, counter?.slot) {
                Sym::Int(t) => Some(t),
                _ => None,
            },
            Follows::Nothing => None,
        }
    }

    /// Locals that nothing reads before they are written.
    fn forget_dead(&mut self, s: &mut State, start: usize) {
        for i in 0..s.frames.len() {
            let ip = match s.frames.get(i + 1) {
                Some(callee) => callee.return_ip,
                None => start,
            };
            let live = self.live_around(ip);
            for (slot, local) in s.frames[i].locals.iter_mut().enumerate() {
                if !live.at(ip, slot) {
                    *local = Sym::Dead;
                }
            }
        }
    }

    /// Something of the same kind, of which nothing is known. What cannot be unknown stays, and
    /// has to be the same in every round.
    fn unknown_like(&mut self, old: &Sym) -> Step<Sym> {
        Ok(match old {
            Sym::Int(_) => Sym::Int(self.bank.var()),
            Sym::Bool(_) => {
                let (any, zero) = (self.bank.var(), self.bank.constant(0));
                Sym::Bool(self.bank.slt(any, zero))
            }
            x if is_float(x) => Sym::Float(Float::Bits(self.bank.var())),
            Sym::Agg(_) | Sym::Conc(Value::Struct { .. } | Value::Sum { .. } | Value::Map(_)) => {
                let Some(old) = self.as_agg(old) else {
                    return stuck(SHAPE);
                };
                let mut new = (*old).clone();
                for field in new.fields.values_mut() {
                    *field = self.unknown_like(field)?;
                }
                self.settle(Sym::Agg(Rc::new(new)))
            }
            Sym::Array(_)
            | Sym::Conc(Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_)) => {
                let Some(old) = self.as_array(old) else {
                    return stuck(SHAPE);
                };
                let items = old.items.iter().map(|item| self.unknown_like(item));
                let items = items.collect::<Step<_>>()?;
                self.settle(Sym::Array(Rc::new(Array {
                    storage: old.storage,
                    items,
                })))
            }
            other => other.clone(),
        })
    }

    /// `old` with unknowns only where `parts` says so.
    fn unknown_parts(&mut self, old: &Sym, parts: &BTreeSet<Path>, path: &mut Path) -> Step<Sym> {
        match parts.range(path.clone()..).next() {
            Some(part) if part == path => return self.unknown_like(old),
            Some(part) if part.starts_with(path) => {}
            _ => return Ok(old.clone()),
        }
        if let Some(agg) = self.as_agg(old) {
            let mut new = (*agg).clone();
            for (i, field) in new.fields.values_mut().enumerate() {
                path.push(i);
                *field = self.unknown_parts(field, parts, path)?;
                path.pop();
            }
            return Ok(self.settle(Sym::Agg(Rc::new(new))));
        }
        let Some(array) = self.as_array(old) else {
            return stuck(SHAPE);
        };
        let mut items = Vec::with_capacity(array.items.len());
        for (i, item) in array.items.iter().enumerate() {
            path.push(i);
            items.push(self.unknown_parts(item, parts, path)?);
            path.pop();
        }
        Ok(self.settle(Sym::Array(Rc::new(Array {
            storage: array.storage,
            items,
        }))))
    }

    /// Note in `found` where `new` is not the same as `any`, unless it is known to change there.
    fn differences(
        &mut self,
        any: &Sym,
        new: &Sym,
        known: Option<&BTreeSet<Path>>,
        path: &mut Path,
        found: &mut BTreeSet<Path>,
    ) -> Step<()> {
        if known.is_some_and(|parts| parts.contains(path)) {
            return match matches!(any, Sym::Dead) || self.is_one_of(any, new) {
                true => Ok(()),
                false => stuck(SHAPE),
            };
        }
        if let (Some(x), Some(y)) = (self.as_agg(any), self.as_agg(new))
            && x.kind == y.kind
            && x.fields.keys().eq(y.fields.keys())
        {
            for (i, (p, q)) in x.fields.values().zip(y.fields.values()).enumerate() {
                path.push(i);
                self.differences(p, q, known, path, found)?;
                path.pop();
            }
            return Ok(());
        }
        if let (Some(x), Some(y)) = (self.as_array(any), self.as_array(new))
            && x.storage == y.storage
            && x.items.len() == y.items.len()
        {
            for (i, (p, q)) in x.items.iter().zip(&y.items).enumerate() {
                path.push(i);
                self.differences(p, q, known, path, found)?;
                path.pop();
            }
            return Ok(());
        }
        if !self.is_same(any, new) {
            found.insert(path.clone());
        }
        Ok(())
    }

    /// Whether `new` is one of the values that `any` stands for, which `unknown_like` made.
    fn is_one_of(&mut self, any: &Sym, new: &Sym) -> bool {
        match (any, new) {
            (Sym::Int(_), Sym::Int(_)) | (Sym::Bool(_), Sym::Bool(_)) => true,
            (Sym::Float(_), new) if is_float(new) => true,
            (Sym::Agg(x), new) => {
                let Some(y) = self.as_agg(new) else {
                    return false;
                };
                x.kind == y.kind
                    && x.fields.len() == y.fields.len()
                    && (x.fields.iter())
                        .zip(&y.fields)
                        .all(|((k, p), (l, q))| k == l && self.is_one_of(p, q))
            }
            (Sym::Array(x), new) => {
                let Some(y) = self.as_array(new) else {
                    return false;
                };
                x.storage == y.storage
                    && x.items.len() == y.items.len()
                    && (x.items.iter())
                        .zip(&y.items)
                        .all(|(p, q)| self.is_one_of(p, q))
            }
            (any, new) => self.is_same(any, new),
        }
    }

    /// Whether both are certainly the same value.
    fn is_same(&mut self, a: &Sym, b: &Sym) -> bool {
        match (a, b) {
            (Sym::Int(x), Sym::Int(y)) | (Sym::Bool(x), Sym::Bool(y)) => x == y,
            (Sym::Conc(x), Sym::Conc(y)) => identical(x, y),
            (x, y) if is_float(x) && is_float(y) => {
                let (Ok(x), Ok(y)) = (self.to_float(x), self.to_float(y)) else {
                    return false;
                };
                self.bits(x) == self.bits(y)
            }
            (Sym::Text(x), Sym::Text(y)) | (Sym::Bytes(x), Sym::Bytes(y)) => x == y,
            (Sym::Written(x), Sym::Written(y)) => x == y,
            (Sym::Closure(f, x), Sym::Closure(g, y)) => {
                f == g
                    && x.len() == y.len()
                    && x.iter().zip(y.iter()).all(|(p, q)| self.is_same(p, q))
            }
            (Sym::Failed(x), Sym::Failed(y)) => self.is_same(x, y),
            // Whatever looks at it stops.
            (Sym::Opaque(_), Sym::Opaque(_)) => true,
            // Nothing reads what was left out when the round began.
            (Sym::Dead, _) => true,
            (Sym::Agg(_), _) | (_, Sym::Agg(_)) => {
                let (Some(x), Some(y)) = (self.as_agg(a), self.as_agg(b)) else {
                    return false;
                };
                Rc::ptr_eq(&x, &y)
                    || (x.kind == y.kind
                        && x.fields.len() == y.fields.len()
                        && (x.fields.iter())
                            .zip(&y.fields)
                            .all(|((k, p), (l, q))| k == l && self.is_same(p, q)))
            }
            (Sym::Array(_), _) | (_, Sym::Array(_)) => {
                let (Some(x), Some(y)) = (self.as_array(a), self.as_array(b)) else {
                    return false;
                };
                Rc::ptr_eq(&x, &y)
                    || (x.storage == y.storage
                        && x.items.len() == y.items.len()
                        && (x.items.iter())
                            .zip(&y.items)
                            .all(|(p, q)| self.is_same(p, q)))
            }
            _ => false,
        }
    }

    /// From here on, `s` stands for any round.
    fn cut_here(
        &mut self,
        s: &mut State,
        start: usize,
        measure: Option<Term>,
        begun: Rc<Begun>,
    ) -> Step<()> {
        let Some(within) = self.loop_around(start) else {
            return stuck("internal error: a loop is gone");
        };
        self.forget_dead(s, begun.from);
        let mut state = s.clone();
        state.cuts.clear();
        s.cuts.push(Rc::new(Cut {
            start,
            within,
            depth: s.frames.len(),
            state,
            measure,
            begun,
        }));
        Ok(())
    }

    /// A round has kept the promise. It ends here if its state is one that was looked at.
    fn comes_back(&mut self, s: &mut State, cut: &Cut, less: bool) -> Step<()> {
        let any = &cut.state;
        self.forget_dead(s, cut.begun.from);
        if s.stack.len() != any.stack.len() || s.iters.len() != any.iters.len() {
            return stuck("internal error: a loop leaves something on the stack");
        }
        let known = self.changing.get(&cut.start).cloned().unwrap_or_default();
        let whole = || BTreeSet::from([Path::new()]);
        let mut found: Vec<(Place, Follows, BTreeSet<Path>)> = Vec::new();
        for (x, y) in any.stack.iter().zip(&s.stack) {
            if !self.is_same(x, y) {
                return stuck(
                    "a loop with `#invariant` is inside of an expression that it changes",
                );
            }
        }
        let mut goes_up = false;
        for (at, y) in s.iters.clone().iter().enumerate() {
            let same = match (&any.iters[at], y) {
                (
                    Iter::Range { cur, end, index },
                    Iter::Range {
                        cur: c,
                        end: e,
                        index: i,
                    },
                ) => {
                    if end != e {
                        return stuck(SHAPE);
                    }
                    match cut.begun.iters.get(&at) {
                        Some((first, zeroth)) => {
                            let (from, to) = (self.bank.slt(*cur, *c), self.bank.sle(*c, *e));
                            let inside = self.bank.and(from, to);
                            let (past, count) =
                                (self.bank.sub(*c, *first), self.bank.sub(*i, *zeroth));
                            let along = self.bank.eq(past, count);
                            let claim = self.bank.and(inside, along);
                            self.require(s, claim, Some("a range goes back".into()), None);
                            goes_up = true;
                            true
                        }
                        None => cur == c && index == i,
                    }
                }
                (
                    Iter::Items { items, index },
                    Iter::Items {
                        items: other,
                        index: i,
                    },
                ) => {
                    if items.len() != other.len() {
                        return stuck(SHAPE);
                    }
                    let same = (items.iter())
                        .zip(other.iter())
                        .all(|(p, q)| self.is_same(p, q));
                    same && index == i
                }
                _ => return stuck(SHAPE),
            };
            if !same {
                let place = Place::Iter(s.iters.len() - 1 - at);
                found.push((place, Follows::Nothing, whole()));
            }
        }
        if let Some(counter) = cut.begun.counter {
            let counted = self.counted(s, counter)?;
            let (Sym::Int(was), Sym::Int(now)) =
                (self.local(any, counter.slot), self.local(s, counter.slot))
            else {
                return stuck(SHAPE);
            };
            let up = self.bank.slt(was, now);
            let claim = self.bank.and(counted, up);
            self.require(s, claim, Some("a counter goes back".into()), None);
            // Below a limit that moves along it could go on forever.
            let limits = (self.local(any, counter.limit), self.local(s, counter.limit));
            goes_up |= self.is_same(&limits.0, &limits.1);
        }
        for (i, frame) in any.frames.iter().enumerate() {
            let up = any.frames.len() - 1 - i;
            for slot in 0..frame.locals.len() {
                let place = Place::Local(up, slot);
                let (x, y) = (
                    frame.locals[slot].clone(),
                    s.frames[i].locals.get(slot).cloned().unwrap_or(super::NULL),
                );
                if let Some((_, how)) = cut.begun.follows.iter().find(|(p, _)| *p == place) {
                    let anchor = self.anchor(s, *how, cut.begun.counter);
                    if !matches!((&y, anchor), (Sym::Int(t), Some(a)) if *t == a) {
                        found.push((place, how.next(), whole()));
                    }
                    continue;
                }
                let mut parts = BTreeSet::new();
                let changes = known.get(&place);
                let old = changes.map(|c| &c.parts);
                self.differences(&x, &y, old, &mut Path::new(), &mut parts)?;
                if !parts.is_empty() {
                    let how = changes.map_or(Follows::Given, |c| c.follows);
                    found.push((place, how, parts));
                }
            }
        }
        if !Rc::ptr_eq(&any.globals, &s.globals) {
            if any.globals.len() != s.globals.len() {
                return stuck(SHAPE);
            }
            for (name, x) in any.globals.iter() {
                let Some(y) = s.globals.get(name).cloned() else {
                    return stuck(SHAPE);
                };
                let place = Place::Global(*name);
                let mut parts = BTreeSet::new();
                let old = known.get(&place).map(|c| &c.parts);
                self.differences(x, &y, old, &mut Path::new(), &mut parts)?;
                if !parts.is_empty() {
                    found.push((place, Follows::Nothing, parts));
                }
            }
        }
        if !found.is_empty() {
            let changing = self.changing.entry(cut.start).or_default();
            for (place, follows, mut parts) in found {
                if let Some(before) = changing.remove(&place) {
                    parts.extend(before.parts);
                }
                changing.insert(place, Change { follows, parts });
            }
            self.again = true;
            return Err(Halt::Done);
        }
        if !less && !goes_up {
            return stuck(NO_END);
        }
        Err(Halt::Done)
    }

    /// Forget the cuts of loops that `s` has left.
    pub(super) fn leave_cuts(s: &mut State) {
        let (depth, ip) = (s.frames.len(), s.ip);
        s.cuts.retain(|cut| {
            let (from, to) = cut.within;
            cut.depth < depth || (cut.depth == depth && (from..=to).contains(&ip))
        });
    }
}
