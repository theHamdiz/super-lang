//! Places inside a variable, such as `grid[i]` or `self.items`, and whether the code ahead
//! replaces what is there.
//!
//! In `self.items = push(self.items, v)` the old array is about to go away, so the push may take
//! it out of its place and change it, instead of copying it.

use super::ownership::Summary;
use crate::bytecode::{Chunk, Op};
use crate::value::Value;
use std::collections::{HashMap, HashSet};
use super_core::{Held, Interner, SymId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Root {
    Slot(u16),
    Global(SymId),
}

/// One step down from a container to a part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Field(SymId),
    /// Index: a constant.
    Const(u32),
    /// Index: whatever this local holds.
    Slot(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub root: Root,
    pub steps: Vec<Step>,
}

impl Place {
    pub fn of(root: Root) -> Self {
        Self {
            root,
            steps: Vec::new(),
        }
    }

    pub fn then(&self, step: Step) -> Self {
        let mut place = self.clone();
        place.steps.push(step);
        place
    }

    pub fn uses(&self, slot: u16) -> bool {
        self.steps.contains(&Step::Slot(slot))
    }
}

/// How far ahead the replacement may be. It comes after the arguments of a whole call.
const WINDOW: usize = 256;

/// What the scan knows about a value.
#[derive(Clone, Debug, PartialEq)]
enum Known {
    Nothing,
    /// A usable index.
    Index(Step),
    /// The container at the first `n` steps of the place.
    Part(usize),
    /// What is going to be stored there.
    New(usize),
}

/// How a step relates to the one the place takes.
#[derive(PartialEq)]
enum Same {
    Yes,
    No,
    Maybe,
}

pub(super) struct Scan<'a> {
    pub chunk: &'a Chunk,
    pub interner: &'a Interner,
    pub summary: &'a Summary,
    /// Ops that control reaches from elsewhere.
    pub targets: &'a HashSet<usize>,
}

impl Scan<'_> {
    fn same(&self, a: Step, b: Step) -> Same {
        let sure = |same: bool| if same { Same::Yes } else { Same::No };
        match (a, b) {
            (Step::Const(a), Step::Const(b)) => {
                let consts = &self.chunk.consts;
                match (consts.get(a as usize), consts.get(b as usize)) {
                    (Some(Value::Int(a)), Some(Value::Int(b))) => sure(a == b),
                    (Some(Value::Str(a)), Some(Value::Str(b))) => sure(a == b),
                    _ => Same::Maybe,
                }
            }
            (Step::Field(a), Step::Field(b)) => sure(a == b),
            (a, b) if a == b => Same::Yes,
            _ => Same::Maybe,
        }
    }

    /// Whether every way on from `from` leads to where `place` gets a new value, without looking
    /// at the old one. `depth`: operands on the stack at `from`.
    pub fn replaced(&self, place: &Place, from: usize, depth: usize) -> bool {
        let stack = vec![Known::Nothing; depth];
        let mut left = 4 * WINDOW;
        self.replacement(place, from, stack, HashMap::new(), &mut left)
            .is_some()
    }

    /// Whether the code at `at` only reports a missing method, without a look at `place`.
    fn stops(&self, at: usize, place: &Place) -> bool {
        for op in self.chunk.ops.iter().skip(at).take(8) {
            match op {
                Op::LoadConst(_) | Op::Nop => {}
                Op::LoadLocal(s) if place.root != Root::Slot(*s) => {}
                Op::CallHost(name, _) => {
                    return self.interner.resolve(*name).ends_with("__no_method");
                }
                _ => return false,
            }
        }
        false
    }

    /// `left`: ops to look at before giving up, on all ways together.
    fn replacement(
        &self,
        place: &Place,
        from: usize,
        mut stack: Vec<Known>,
        mut slots: HashMap<u16, Known>,
        left: &mut usize,
    ) -> Option<()> {
        let mut next = from;
        while *left > 0 {
            *left -= 1;
            let pc = next;
            let op = self.chunk.ops.get(pc)?;
            next += 1;
            match op {
                // A way that ends the program needs no new value.
                Op::Jump(t) if *t as usize > pc => {
                    next = *t as usize;
                    continue;
                }
                Op::JumpIfFalse(t) if *t as usize > pc => {
                    if matches!(stack.pop()?, Known::Part(_)) {
                        return None;
                    }
                    let other = *t as usize;
                    if !self.stops(other, place) {
                        self.replacement(place, other, stack.clone(), slots.clone(), left)?;
                    }
                    continue;
                }
                op if op.jump_target().is_some() => return None,
                Op::Nop | Op::ScopeEnter | Op::ScopeExit => continue,
                // The value stays what it is, or the program stops.
                Op::Hold(Held::Str | Held::Named(_), _) => continue,
                Op::LoadConst(c) => {
                    stack.push(Known::Index(Step::Const(*c)));
                    continue;
                }
                Op::LoadLocal(s) => {
                    let known = match slots.get(s) {
                        _ if place.root == Root::Slot(*s) => Known::Part(0),
                        Some(known) => known.clone(),
                        None => Known::Index(Step::Slot(*s)),
                    };
                    stack.push(known);
                    continue;
                }
                Op::LoadGlobal(g) => {
                    let here = place.root == Root::Global(*g);
                    stack.push(if here { Known::Part(0) } else { Known::Nothing });
                    continue;
                }
                Op::StoreLocal(s) => {
                    let known = stack.pop()?;
                    if place.root == Root::Slot(*s) {
                        return (known == Known::New(0)).then_some(());
                    }
                    if place.uses(*s) || matches!(known, Known::Part(_)) {
                        return None;
                    }
                    slots.insert(*s, known);
                    continue;
                }
                Op::StoreGlobal(g) if place.root == Root::Global(*g) => {
                    return (stack.pop()? == Known::New(0)).then_some(());
                }
                Op::Dup => {
                    let top = stack.last()?.clone();
                    stack.push(top);
                    continue;
                }
                Op::Pop => {
                    stack.pop()?;
                    continue;
                }
                Op::GetField(f) if matches!(stack.last(), Some(Known::Part(_))) => {
                    let base = stack.pop()?;
                    stack.push(self.part(place, base, Step::Field(*f))?);
                    continue;
                }
                Op::IndexGet if matches!(stack.iter().nth_back(1), Some(Known::Part(_))) => {
                    let step = stack.pop()?;
                    let base = stack.pop()?;
                    let Known::Index(step) = step else {
                        return None;
                    };
                    stack.push(self.part(place, base, step)?);
                    continue;
                }
                Op::SetField(f) if matches!(stack.iter().nth_back(1), Some(Known::Part(_))) => {
                    let value = stack.pop()?;
                    let base = stack.pop()?;
                    stack.push(self.put(place, base, Step::Field(*f), value)?);
                    continue;
                }
                Op::IndexSet if matches!(stack.iter().nth_back(2), Some(Known::Part(_))) => {
                    let value = stack.pop()?;
                    let Known::Index(step) = stack.pop()? else {
                        return None;
                    };
                    let base = stack.pop()?;
                    stack.push(self.put(place, base, step, value)?);
                    continue;
                }
                Op::Move(to, from) => {
                    let root = |s: &u16| place.root == Root::Slot(*s);
                    if root(to) || root(from) || place.uses(*to) {
                        return None;
                    }
                    slots.insert(*to, Known::Nothing);
                    continue;
                }
                Op::Return
                | Op::Halt
                | Op::Panic
                | Op::Spawn(_)
                | Op::IterSetIt
                | Op::ParEachBegin(_) => return None,
                Op::CallMut(_, _, wb) => {
                    for (slot, _) in self.chunk.mut_writebacks.get(*wb as usize)? {
                        if place.root == Root::Slot(*slot) || place.uses(*slot) {
                            return None;
                        }
                        slots.insert(*slot, Known::Nothing);
                    }
                }
                _ => {}
            }
            if let Root::Global(g) = place.root
                && self.summary.call_touches(op, g)
            {
                return None;
            }
            // Any other op may look at its operands, all the way down.
            let (pops, pushes) = op.stack_effect();
            for _ in 0..pops {
                if matches!(stack.pop()?, Known::Part(_)) {
                    return None;
                }
            }
            stack.extend(std::iter::repeat_n(Known::Nothing, pushes));
        }
        None
    }

    /// `base.step` where `base` holds the place or lies next to it.
    fn part(&self, place: &Place, base: Known, step: Step) -> Option<Known> {
        let Known::Part(n) = base else {
            return Some(Known::Nothing);
        };
        match self.same(*place.steps.get(n)?, step) {
            Same::No => Some(Known::Nothing),
            Same::Yes if n + 1 < place.steps.len() => Some(Known::Part(n + 1)),
            _ => None,
        }
    }

    /// `base.step = value`
    fn put(&self, place: &Place, base: Known, step: Step, value: Known) -> Option<Known> {
        let Known::Part(n) = base else {
            return None;
        };
        let done = n + 1 == place.steps.len() || value == Known::New(n + 1);
        let same = self.same(*place.steps.get(n)?, step) == Same::Yes;
        (same && done && !matches!(value, Known::Part(_))).then_some(Known::New(n))
    }

    /// The operand on top at `from` is stored without being changed: the locals and the place
    /// that get it, as long as nothing reads their old values before.
    pub fn stores(&self, from: usize, depth: usize) -> (Vec<Root>, Option<Place>) {
        let mut roots = Vec::new();
        let mut stack = vec![Track::Other; depth.saturating_sub(1)];
        stack.push(Track::It);
        let mut slots: HashMap<u16, Track> = HashMap::new();
        let mut read = HashSet::new();
        let ops = self.chunk.ops.get(from..).unwrap_or_default();
        for (pc, op) in (from..).zip(ops).take(16) {
            if self.targets.contains(&pc) || op.jump_target().is_some() {
                break;
            }
            let (pops, pushes) = op.stack_effect();
            let mut popped = Vec::new();
            for _ in 0..pops {
                popped.extend(stack.pop());
            }
            let next = match (op, popped.as_slice()) {
                (Op::StoreLocal(s), [Track::It]) => {
                    if !read.contains(&Root::Slot(*s)) {
                        roots.push(Root::Slot(*s));
                    }
                    slots.insert(*s, Track::It);
                    continue;
                }
                (Op::StoreGlobal(g), [Track::It]) => {
                    if !read.contains(&Root::Global(*g)) {
                        roots.push(Root::Global(*g));
                    }
                    continue;
                }
                (Op::Hold(Held::Str | Held::Named(_), _), [track]) => track.clone(),
                (Op::Dup, []) => stack.last().cloned().unwrap_or(Track::Other),
                (Op::Pop | Op::Nop, _) => continue,
                (Op::LoadConst(c), _) => Track::Index(Step::Const(*c)),
                (Op::LoadLocal(s), _) => match slots.get(s) {
                    Some(track) => track.clone(),
                    None => {
                        read.insert(Root::Slot(*s));
                        Track::At(Place::of(Root::Slot(*s)))
                    }
                },
                (Op::LoadGlobal(g), _) => {
                    read.insert(Root::Global(*g));
                    Track::At(Place::of(Root::Global(*g)))
                }
                (Op::GetField(f), [Track::At(place)]) => Track::At(place.then(Step::Field(*f))),
                (Op::IndexGet, [step, Track::At(place)]) => match step.step() {
                    Some(step) => Track::At(place.then(step)),
                    None => break,
                },
                (Op::SetField(f), [Track::It, Track::At(place)]) => {
                    return (roots, Some(place.then(Step::Field(*f))));
                }
                (Op::IndexSet, [Track::It, step, Track::At(place)]) => {
                    return (roots, step.step().map(|step| place.then(step)));
                }
                _ => break,
            };
            stack.extend(std::iter::repeat_n(next, pushes));
        }
        (roots, None)
    }
}

/// What `Scan::stores` knows about a value.
#[derive(Clone, Debug)]
enum Track {
    Other,
    It,
    Index(Step),
    At(Place),
}

impl Track {
    fn step(&self) -> Option<Step> {
        match self {
            Self::Index(step) => Some(*step),
            Self::At(Place {
                root: Root::Slot(s),
                steps,
            }) if steps.is_empty() => Some(Step::Slot(*s)),
            _ => None,
        }
    }
}
