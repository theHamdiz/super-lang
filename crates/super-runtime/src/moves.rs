//! Turns the last read of a local into a move, when the VM loads a program.
//!
//! Arrays are shared on copy and copied on write. In `xs = push(xs, v)` the old `xs` is dead
//! once it has been read, but a plain read leaves a second reference behind, and the push has
//! to copy the whole array. Moving the value out of the local keeps it uniquely owned, all the
//! way down through the call, so the push happens in place. The same goes for a field that is
//! about to be replaced, as in `self.items = push(self.items, v)`, and for a global that is, as
//! in `cache[key] = v`.
//!
//! A value with a `drop` method goes away when its last holder does, so in functions that handle
//! such values ([`crate::drops`]) a move must not change when that is. There a variable is only
//! moved from when the op that takes the value also gives its new value, as the push above does.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use super_core::{Interner, SymId};

use crate::bytecode::{Chunk, ELSEWHERE, FunctionChunk, Op};
use crate::places::{Place, Root};

/// A set of local slots.
pub(crate) type Live = Vec<u64>;

fn set(live: &mut Live, slot: u16, on: bool) {
    let (word, bit) = (usize::from(slot) / 64, 1u64 << (slot % 64));
    if on {
        live[word] |= bit;
    } else {
        live[word] &= !bit;
    }
}

pub(crate) fn has(live: &[u64], slot: u16) -> bool {
    live[usize::from(slot) / 64] & (1 << (slot % 64)) != 0
}

fn join(into: &mut Live, from: &Live) -> bool {
    let mut changed = false;
    for (a, b) in into.iter_mut().zip(from) {
        changed |= *b & !*a != 0;
        *a |= b;
    }
    changed
}

/// Replace every `LoadLocal` whose slot is overwritten or never used afterwards.
pub(crate) fn mark_moves(chunk: &mut Chunk, interner: &Interner) {
    mark(chunk, interner, |_| true, false);
}

/// The same for code that older code may still call, with `@` arguments of its own.
pub(crate) fn mark_moves_live(chunk: &mut Chunk, interner: &Interner) {
    mark(chunk, interner, |_| true, true);
}

/// The same for native code. It has the ops of [`crate::places`] only where values with a `drop`
/// method are handled, so that it does there exactly what the VM does.
pub(crate) fn mark_moves_for_c(chunk: &mut Chunk, interner: &Interner) {
    mark(chunk, interner, |drops| drops, false);
}

/// The `LoadGlobal` ops whose global is replaced before anything looks at it again.
pub(crate) fn global_moves(chunk: &Chunk, interner: &Interner) -> HashSet<usize> {
    let mut marked = chunk.clone();
    mark(&mut marked, interner, |_| false, false);
    (marked.ops.iter().enumerate())
        .filter(|(_, op)| matches!(op, Op::TakeGlobal(_)))
        .map(|(at, _)| at)
        .collect()
}

/// `with_places` tells whether to look for them in code that does, or does not, handle values
/// with a `drop` method.
fn mark(chunk: &mut Chunk, interner: &Interner, with_places: fn(bool) -> bool, live: bool) {
    let end = chunk.ops.len();
    let starts = body_starts(chunk);

    let methods: Vec<usize> = (chunk.drops.kinds.iter())
        .filter_map(|kind| kind.function.map(usize::from))
        .collect();
    let mut drops = vec![false; end];
    for (i, &(start, function)) in starts.iter().enumerate() {
        let stop = starts.get(i + 1).map_or(end, |(next, _)| *next);
        let on = function.map_or(chunk.drops.top_level, |f| chunk.functions[f].drops);
        drops[start.min(end)..stop.min(end)].fill(on);
    }

    let reach = reach_of_functions(chunk, &starts, &methods, interner);
    let mut dropping = Reach::default();
    for method in methods {
        dropping.extend(&reach[method]);
    }
    let droppers = Droppers {
        drops,
        reach: dropping,
    };
    if with_places(!chunk.drops.kinds.is_empty()) {
        let returned = returned_params(chunk, live);
        let mut ended = HashSet::new();
        for (i, &(start, function)) in starts.iter().enumerate() {
            let stop = starts.get(i + 1).map_or(end, |(next, _)| *next);
            let returned = function.map_or(&[][..], |f| &returned[f]);
            ended.extend(last_reads(chunk, start..stop, returned));
            ended.extend(only_reads(chunk, start..stop, returned));
        }
        crate::places::mark_places(chunk, &reach, &droppers, &ended, with_places, interner);
    }

    let returned = returned_params(chunk, live);
    let mut moves = Vec::new();
    for (i, &(start, function)) in starts.iter().enumerate() {
        let stop = starts.get(i + 1).map_or(end, |(next, _)| *next);
        let returned = function.map_or(&[][..], |f| &returned[f]);
        let drops = droppers.drops.get(start) == Some(&true);
        let mut last = last_reads(chunk, start..stop, returned);
        if drops {
            let mut kept: HashSet<u16> = returned.iter().copied().collect();
            kept.extend(chunk.ops[start..stop].iter().filter_map(|op| match op {
                Op::Release(slot) => Some(*slot),
                _ => None,
            }));
            last.retain(|at| match chunk.ops[*at] {
                Op::LoadLocal(slot) if kept.contains(&slot) => {
                    comes_back(chunk, interner, at + 1, Some(slot))
                }
                _ => true,
            });
            // Its release at the end counts as a read, so these are not among the last ones.
            last.extend((start..stop).filter(|at| match chunk.ops[*at] {
                Op::LoadLocal(slot) => {
                    kept.contains(&slot)
                        && !returned.contains(&slot)
                        && is_result(chunk, interner, *at, slot, CALLS_DEEP)
                }
                _ => false,
            }));
        }
        moves.extend(last);
    }
    for at in moves {
        if let Op::LoadLocal(slot) = chunk.ops[at] {
            chunk.ops[at] = Op::TakeLocal(slot);
        }
    }
    let jumps = Jumps::of(&chunk.ops);
    mark_field_moves(chunk, &jumps, &droppers, interner);
    mark_global_moves(chunk, &jumps, &reach, &droppers, interner);
}

/// Code that handles values with a `drop` method.
#[derive(Default)]
pub(crate) struct Droppers {
    /// For each op, whether it is part of such code.
    pub drops: Vec<bool>,
    /// What the `drop` methods do. Any op there may run them.
    pub reach: Reach,
}

impl Droppers {
    /// Whether `global` cannot be empty for a moment at `at`, where a `drop` method may see it.
    pub(crate) fn may_touch(&self, at: usize, global: SymId) -> bool {
        self.drops[at] && self.reach.may_touch(global)
    }
}

/// Longest stretch of code searched for the op that takes a value.
const TAKER_WINDOW: usize = 512;

/// Whether the op that takes the value on the stack at `from` makes the new value of the place
/// that it came from, so that taking it out of there lets go of nothing. With `slot`, that new
/// value has to go right back there.
pub(crate) fn comes_back(
    chunk: &Chunk,
    interner: &Interner,
    from: usize,
    slot: Option<u16>,
) -> bool {
    // Values above it, for each op that control may come to.
    let mut heights = BTreeMap::from([(from, 0usize)]);
    let (at, operand) = loop {
        let Some((at, height)) = heights.pop_first() else {
            return false;
        };
        let Some(op) = chunk.ops.get(at).filter(|_| at < from + TAKER_WINDOW) else {
            return false;
        };
        let (pops, pushes) = op.stack_effect();
        let Some(left) = height.checked_sub(pops) else {
            // Another way may lead past here.
            if !heights.is_empty() {
                return false;
            }
            break (at, pops - height - 1);
        };
        if let Some(target) = op.jump_target() {
            if target as usize <= at {
                return false;
            }
            heights.insert(target as usize, left + pushes);
        }
        if !matches!(op, Op::Jump(_) | Op::Return | Op::Halt | Op::Panic) {
            heights.insert(at + 1, left + pushes);
        }
    };
    let changes = match &chunk.ops[at] {
        Op::CallMut(_, _, id) => {
            let pairs = chunk.mut_writebacks.get(usize::from(*id));
            return pairs.into_iter().flatten().any(|(to, param)| {
                usize::from(*param) == operand && slot.is_none_or(|slot| *to == slot)
            });
        }
        Op::CallHost(name, _) => {
            let name = interner.resolve(*name);
            crate::vm::is_array_fn(name.rsplit_once('.').map_or(name, |(_, bare)| bare))
        }
        Op::Call(f, _) => gives_back(chunk, interner, *f, CALLS_DEEP),
        Op::SetField(_) | Op::IndexSet | Op::StoreSliceUnchecked | Op::Add => true,
        _ => false,
    };
    let mut next = chunk.ops[at + 1..]
        .iter()
        .filter(|op| !matches!(op, Op::Nop | Op::Dup));
    changes
        && operand == 0
        && slot.is_none_or(|slot| matches!(next.next(), Some(Op::StoreLocal(to)) if *to == slot))
}

/// How many calls within calls [`gives_back`] looks into.
const CALLS_DEEP: usize = 8;

/// Whether all that the first argument of `function` holds is in its result, as with `arr_push`.
fn gives_back(chunk: &Chunk, interner: &Interner, function: u16, deep: usize) -> bool {
    let Some(f) = chunk.functions.get(usize::from(function)) else {
        return false;
    };
    let start = f.entry as usize;
    let first = chunk.ops.get(start);
    matches!(first, Some(Op::LoadLocal(0) | Op::TakeLocal(0)))
        && f.mut_params.first() != Some(&true)
        && is_result(chunk, interner, start, 0, deep)
}

/// Whether the list in `slot`, read at `at`, is part of the result of the function, as in
/// `=> arr_push(slot, x)`. Then nothing in it is let go of early if it is moved.
fn is_result(chunk: &Chunk, interner: &Interner, at: usize, slot: u16, deep: usize) -> bool {
    let mut height = 0;
    for (i, op) in chunk.ops.iter().enumerate().skip(at + 1).take(TAKER_WINDOW) {
        let kept = match op {
            Op::LoadLocal(other) | Op::TakeLocal(other) if *other != slot => {
                height += 1;
                continue;
            }
            Op::LoadConst(_) => {
                height += 1;
                continue;
            }
            Op::CallHost(name, args) => {
                let name = interner.resolve(*name);
                height + 1 == usize::from(*args)
                    && matches!(name, "host.sys_arr_push" | "sys_arr_push")
            }
            Op::Call(f, args) => {
                height + 1 == usize::from(*args)
                    && deep > 0
                    && gives_back(chunk, interner, *f, deep - 1)
            }
            _ => false,
        };
        let mut rest = chunk.ops[i + 1..].iter();
        let next = rest.find(|op| !matches!(op, Op::Nop | Op::Release(_)));
        return kept && matches!(next, Some(Op::Return));
    }
    false
}

/// Where bodies begin, in order, and whose they are. Control never runs from one into the next,
/// except between tests.
pub(crate) fn body_starts(chunk: &Chunk) -> Vec<(usize, Option<usize>)> {
    let mut starts = vec![(0, None)];
    let here = chunk.functions.iter().enumerate();
    let here = here.filter(|(_, f)| f.entry != ELSEWHERE);
    starts.extend(here.map(|(idx, f)| (f.entry as usize, Some(idx))));
    starts.extend(chunk.tests.iter().map(|t| (t.entry as usize, None)));
    if chunk.drops.top_level
        && let Some(Op::Jump(main)) = chunk.ops.first()
    {
        starts.push((*main as usize, None));
    }
    starts.sort_unstable_by_key(|(at, function)| (*at, function.is_none()));
    starts.dedup_by_key(|(at, _)| *at);
    starts
}

/// The parameters of each function that a call with `@` arguments copies back when it returns.
/// `live`: calls may also come from older code, which is not here to look at.
pub(crate) fn returned_params(chunk: &Chunk, live: bool) -> Vec<Vec<u16>> {
    let mut returned: Vec<Vec<u16>> = vec![Vec::new(); chunk.functions.len()];
    for op in &chunk.ops {
        if let Op::CallMut(f, _, id) = op
            && let (Some(params), Some(pairs)) = (
                returned.get_mut(usize::from(*f)),
                chunk.mut_writebacks.get(usize::from(*id)),
            )
        {
            for (_, param) in pairs {
                if !params.contains(param) {
                    params.push(*param);
                }
            }
        }
    }
    for (params, f) in returned.iter_mut().zip(&chunk.functions) {
        // The caller lets go of a value with a `drop` method that it does not want back.
        if live || f.drops {
            let mutable = f.mut_params.iter().enumerate().filter(|(_, m)| **m);
            params.extend(mutable.map(|(at, _)| at as u16));
            params.sort_unstable();
            params.dedup();
        }
    }
    returned
}

/// The place that an op of [`crate::places`] works on.
pub(crate) fn places_of<'c>(chunk: &'c Chunk, op: &Op) -> Option<&'c Place> {
    match op {
        Op::PlaceTake(at) | Op::PlaceSet(at, _) | Op::PlaceSetIt(at) => {
            chunk.places.get(*at as usize)
        }
        _ => None,
    }
}

/// Whether control can reach an op from somewhere else than the op before it.
/// For every op, the first and the last position that jumps to it.
pub(crate) struct Jumps(Vec<Option<(usize, usize)>>);

impl Jumps {
    pub(crate) fn of(ops: &[Op]) -> Self {
        let mut sources = vec![None; ops.len() + 1];
        for (at, op) in ops.iter().enumerate() {
            if let Some(entry) = op.jump_target().and_then(|t| sources.get_mut(t as usize)) {
                let (first, _) = entry.unwrap_or((at, at));
                *entry = Some((first, at));
            }
        }
        Self(sources)
    }

    pub(crate) fn sources(&self, at: usize) -> Option<(usize, usize)> {
        self.0.get(at).copied().flatten()
    }

    /// Does any jump lead into `range`?
    pub(crate) fn enter(&self, mut range: Range<usize>) -> bool {
        range.any(|at| self.sources(at).is_some())
    }

    /// Does control that reaches the start of `range` always get to its end, whatever way it
    /// takes in between, and does no other way lead there?
    fn enclosed(&self, ops: &[Op], range: Range<usize>) -> bool {
        let inside = |at: usize| range.start <= at && at <= range.end;
        ops[range.clone()]
            .iter()
            .all(|op| op.jump_target().is_none_or(|t| inside(t as usize)))
            && (range.start..=range.end).all(|at| {
                self.sources(at)
                    .is_none_or(|(first, last)| range.start <= first && last < range.end)
            })
    }
}

/// What a function does with globals, its callees included.
#[derive(Clone, Default)]
pub(crate) struct Reach {
    globals: HashSet<SymId>,
    /// It runs code that is not known here, or starts a task, which copies every global.
    anything: bool,
}

impl Reach {
    pub(crate) fn may_touch(&self, global: SymId) -> bool {
        self.anything || self.globals.contains(&global)
    }

    fn extend(&mut self, other: &Self) {
        self.anything |= other.anything;
        self.globals.extend(&other.globals);
    }

    fn size(&self) -> (usize, bool) {
        (self.globals.len(), self.anything)
    }
}

/// Whether the op can run code this pass does not see.
pub(crate) fn is_opaque(op: &Op, interner: &Interner) -> bool {
    match op {
        Op::CallHost(name, _) => {
            let name = interner.resolve(*name);
            let bare = crate::traits::bare_name(name);
            !crate::vm::is_pure_host_fn(bare) && !crate::traits::is_intrinsic(bare)
        }
        Op::CallValue(_) | Op::Spawn(_) | Op::ParEachBegin(_) => true,
        _ => false,
    }
}

fn reach_of_functions(
    chunk: &Chunk,
    starts: &[(usize, Option<usize>)],
    dropping: &[usize],
    interner: &Interner,
) -> Vec<Reach> {
    let mut reach = vec![Reach::default(); chunk.functions.len()];
    let mut calls = vec![HashSet::new(); chunk.functions.len()];
    for (i, &(start, function)) in starts.iter().enumerate() {
        let Some(f) = function else { continue };
        if chunk.functions[f].drops {
            calls[f].extend(dropping);
        }
        let stop = starts.get(i + 1).map_or(chunk.ops.len(), |(next, _)| *next);
        for op in &chunk.ops[start..stop] {
            match op {
                Op::LoadGlobal(g) | Op::StoreGlobal(g) => {
                    reach[f].globals.insert(*g);
                }
                Op::Call(callee, _) | Op::CallMut(callee, _, _) => {
                    calls[f].insert(usize::from(*callee));
                }
                op => reach[f].anything |= is_opaque(op, interner),
            }
        }
    }
    loop {
        let mut changed = false;
        for (f, callees) in calls.iter().enumerate() {
            let before = reach[f].size();
            for callee in callees {
                let callee = reach.get(*callee).cloned().unwrap_or(Reach {
                    anything: true,
                    ..Reach::default()
                });
                reach[f].extend(&callee);
            }
            changed |= reach[f].size() != before;
        }
        if !changed {
            return reach;
        }
    }
}

/// Turn `global` or `global.f`, read shortly before it is replaced, into a move.
fn mark_global_moves(
    chunk: &mut Chunk,
    jumps: &Jumps,
    reach: &[Reach],
    droppers: &Droppers,
    interner: &Interner,
) {
    let mut moves = Vec::new();
    for (at, op) in chunk.ops.iter().enumerate() {
        let &Op::LoadGlobal(global) = op else {
            continue;
        };
        let Some(next) = next_use(chunk, jumps, reach, interner, at + 1, global) else {
            continue;
        };
        let field = usize::from(matches!(chunk.ops[at + 1], Op::GetField(_)));
        if droppers.drops[at]
            && (droppers.may_touch(at, global)
                || !comes_back(chunk, interner, at + 1 + field, None))
        {
            continue;
        }
        match (&chunk.ops[at + 1], &chunk.ops[next..]) {
            (_, [Op::StoreGlobal(_), ..]) => moves.push((at, Op::TakeGlobal(global))),
            // `global.f = <local>`
            (
                Op::GetField(field),
                [
                    _,
                    Op::LoadLocal(_) | Op::TakeLocal(_),
                    Op::SetField(set),
                    Op::StoreGlobal(g),
                    ..,
                ],
            ) if set == field && *g == global && !jumps.enter(next + 1..next + 4) => {
                moves.push((at, Op::TakeGlobalField(global, *field)));
            }
            _ => {}
        }
    }
    for (at, op) in moves {
        if matches!(op, Op::TakeGlobalField(..)) {
            chunk.ops[at + 1] = Op::Nop;
        }
        chunk.ops[at] = op;
    }
}

/// The next op that loads or stores `global`, if the code from `from` on always gets there.
fn next_use(
    chunk: &Chunk,
    jumps: &Jumps,
    reach: &[Reach],
    interner: &Interner,
    from: usize,
    global: SymId,
) -> Option<usize> {
    let stop = chunk.ops.len().min(from + GLOBAL_WINDOW);
    for at in from..stop {
        let op = &chunk.ops[at];
        match op {
            Op::LoadGlobal(g) | Op::StoreGlobal(g) if *g == global => {
                return jumps.enclosed(&chunk.ops, from..at).then_some(at);
            }
            op if places_of(chunk, op).is_some_and(|p| p.root == Root::Global(global)) => {
                return None;
            }
            Op::Return | Op::Halt | Op::Panic => return None,
            Op::Call(f, _) | Op::CallMut(f, _, _) => {
                if reach
                    .get(usize::from(*f))
                    .is_none_or(|r| r.may_touch(global))
                {
                    return None;
                }
            }
            op if is_opaque(op, interner) => return None,
            _ => {}
        }
    }
    None
}

/// Longest stretch of code searched for the store that replaces a field.
const FIELD_WINDOW: usize = 512;

/// The same for a global. Its replacement comes after the arguments of a whole call.
const GLOBAL_WINDOW: usize = 256;

/// Turn `local.f`, read shortly before `local.f = …`, into a move of the field.
fn mark_field_moves(chunk: &mut Chunk, jumps: &Jumps, droppers: &Droppers, interner: &Interner) {
    let ops = &chunk.ops;
    let mut moves = Vec::new();
    for at in 0..ops.len().saturating_sub(1) {
        if let (Op::LoadLocal(slot), Op::GetField(field)) = (&ops[at], &ops[at + 1])
            && !jumps.enter(at + 1..at + 2)
            && replaces_field(chunk, jumps, at + 2, *slot, *field)
            && (!droppers.drops[at]
                || comes_back(chunk, interner, at + 2, None)
                || lent_to_a_method(chunk, interner, at + 2))
        {
            moves.push((at, *slot, *field));
        }
    }
    for (at, slot, field) in moves {
        chunk.ops[at] = Op::TakeField(slot, field);
        chunk.ops[at + 1] = Op::Nop;
    }
}

/// Whether the field on the stack at `from` is the receiver of `@local.field.method(…)`: it gets a
/// slot of its own, the method changes it there, and what it lets go of is gone at the latest when
/// the call returns.
fn lent_to_a_method(chunk: &Chunk, interner: &Interner, from: usize) -> bool {
    let Some(&Op::StoreLocal(aside)) = chunk.ops.get(from) else {
        return false;
    };
    let rest = chunk
        .ops
        .iter()
        .enumerate()
        .skip(from + 1)
        .take(TAKER_WINDOW);
    for (at, op) in rest {
        match op {
            Op::LoadLocal(s) | Op::TakeLocal(s) if *s == aside => {
                return comes_back(chunk, interner, at + 1, Some(aside));
            }
            Op::StoreLocal(s) | Op::Release(s) | Op::TakeField(s, _) if *s == aside => {
                return false;
            }
            op if op.jump_target().is_some() => return false,
            _ => {}
        }
    }
    false
}

/// Whether the code from `from` on always gets to `slot.field = <local>`, without touching `slot`
/// before that. There may be branches on the way, as when the type of the field decides which
/// method is called.
fn replaces_field(chunk: &Chunk, jumps: &Jumps, from: usize, slot: u16, field: SymId) -> bool {
    let ops = &chunk.ops;
    let last = ops.len().min(from + FIELD_WINDOW);
    for at in from..last {
        match &ops[at] {
            Op::LoadLocal(s) | Op::TakeLocal(s) if *s == slot => {
                return at + 2 < ops.len()
                    && !jumps.enter(at + 1..at + 3)
                    && matches!(&ops[at + 1], Op::LoadLocal(v) | Op::TakeLocal(v) if *v != slot)
                    && matches!(&ops[at + 2], Op::SetField(f) if *f == field)
                    && jumps.enclosed(ops, from..at);
            }
            Op::StoreLocal(s) | Op::TakeField(s, _) | Op::Release(s) if *s == slot => return false,
            op if places_of(chunk, op).is_some_and(|p| p.slots().any(|s| s == slot)) => {
                return false;
            }
            Op::Move(a, b) if *a == slot || *b == slot => return false,
            Op::CallMut(_, _, id) => {
                let pairs = chunk.mut_writebacks.get(usize::from(*id));
                if pairs.is_none_or(|pairs| pairs.iter().any(|(s, _)| *s == slot)) {
                    return false;
                }
            }
            Op::Return | Op::Halt | Op::Panic | Op::Spawn(_) | Op::ParEachBegin(_) => return false,
            _ => {}
        }
    }
    false
}

/// Positions of the `LoadLocal`s in one body after which the slot is dead.
fn last_reads(chunk: &Chunk, body: Range<usize>, returned: &[u16]) -> Vec<usize> {
    let Some(highest) = highest_slot(chunk, body.clone(), returned) else {
        return Vec::new();
    };
    let words = usize::from(highest) / 64 + 1;
    let last = body.end - 1;
    let mut moves = Vec::new();
    flow(chunk, body, returned, words, |at, op, after, _| {
        // Every round starts over at the end; the last one is right.
        if at == last {
            moves.clear();
        }
        if matches!(op, Op::LoadLocal(slot) if !has(after, *slot)) {
            moves.push(at);
        }
    });
    moves
}

/// Positions of the `LoadLocal`s in one body that are the only read of their slot. A release at
/// the end does not count: it finds nothing when the value is gone.
fn only_reads(chunk: &Chunk, body: Range<usize>, returned: &[u16]) -> Vec<usize> {
    let mut reads: BTreeMap<u16, Option<usize>> = BTreeMap::new();
    let mut other = |slot: u16| {
        reads.insert(slot, None);
    };
    returned.iter().copied().for_each(&mut other);
    for op in &chunk.ops[body.clone()] {
        match op {
            Op::Move(_, from) => other(*from),
            Op::LoopStep { counter, limit, .. } => {
                other(*counter);
                other(*limit);
            }
            Op::Spawn(f) => match chunk.functions.get(usize::from(*f)) {
                Some(FunctionChunk {
                    captures: Some(slots),
                    ..
                }) => slots.iter().copied().for_each(&mut other),
                _ => return Vec::new(),
            },
            _ => {}
        }
    }
    for at in body {
        if let Op::LoadLocal(slot) = chunk.ops[at] {
            reads
                .entry(slot)
                .and_modify(|only| *only = None)
                .or_insert(Some(at));
        }
    }
    reads.into_values().flatten().collect()
}

/// The highest slot that the ops of a body name.
pub(crate) fn highest_slot(chunk: &Chunk, body: Range<usize>, returned: &[u16]) -> Option<u16> {
    chunk.ops[body]
        .iter()
        .filter_map(|op| match op {
            Op::LoadLocal(a) | Op::TakeLocal(a) | Op::TakeField(a, _) | Op::StoreLocal(a) => {
                Some(*a)
            }
            Op::Release(a) => Some(*a),
            Op::Spawn(f) => {
                let task = chunk.functions.get(usize::from(*f))?;
                task.captures.iter().flatten().copied().max()
            }
            Op::Move(a, b) => Some(*a.max(b)),
            Op::LoopStep { counter, limit, .. } => Some(*counter.max(limit)),
            Op::CallMut(_, _, id) => writebacks(chunk, *id).max(),
            op => places_of(chunk, op).and_then(|p| p.slots().max()),
        })
        .chain(returned.iter().copied())
        .max()
}

fn writebacks(chunk: &Chunk, id: u16) -> impl Iterator<Item = u16> + '_ {
    let pairs = chunk.mut_writebacks.get(usize::from(id));
    pairs.into_iter().flatten().map(|(slot, _)| *slot)
}

/// Which slots may still be read before and after each op of a body, in `words` words. `see` gets
/// the position, the op and both sets, from the last op to the first, and that several times over
/// until nothing changes; what it is told last is right.
pub(crate) fn flow(
    chunk: &Chunk,
    body: Range<usize>,
    returned: &[u16],
    words: usize,
    mut see: impl FnMut(usize, &Op, &Live, &Live),
) {
    let ops = &chunk.ops[body.clone()];
    let nothing: Live = vec![0; words];
    let everything: Live = vec![u64::MAX; words];
    // Statements outside of functions share no variables with the test that follows them.
    let mut entries = chunk.functions.iter().map(|f| f.entry as usize);
    let own_locals = chunk.drops.top_level && !entries.any(|entry| entry == body.start);

    // What is live at each jump target, grown until it stops changing.
    let mut at_target: Vec<Option<Live>> = vec![None; ops.len()];
    for op in ops {
        if let Some(at) = op.jump_target().and_then(|t| local(t, &body)) {
            at_target[at] = Some(nothing.clone());
        }
    }
    let mut after = nothing.clone();
    loop {
        let mut changed = false;
        // Running off the end of the body does not happen; if it did, anything may be read.
        let mut live = if own_locals { &nothing } else { &everything }.clone();
        for (at, op) in ops.iter().enumerate().rev() {
            if let Some(target) = op.jump_target() {
                if matches!(op, Op::Jump(_)) {
                    live.clone_from(&nothing);
                }
                match local(target, &body).and_then(|t| at_target[t].as_ref()) {
                    Some(there) => join(&mut live, there),
                    None if own_locals => false,
                    None => join(&mut live, &everything),
                };
            }
            after.clone_from(&live);
            match op {
                Op::Return => {
                    live.clone_from(&nothing);
                    for slot in returned {
                        set(&mut live, *slot, true);
                    }
                }
                Op::Halt | Op::Panic => live.clone_from(&nothing),
                // The task starts with a copy of every local, or of those that it uses.
                Op::Spawn(f) => match chunk.functions.get(usize::from(*f)) {
                    Some(FunctionChunk {
                        captures: Some(slots),
                        ..
                    }) => slots.iter().for_each(|slot| set(&mut live, *slot, true)),
                    _ => live.clone_from(&everything),
                },
                Op::StoreLocal(slot) => set(&mut live, *slot, false),
                // The value has to be there until then.
                Op::Release(slot) => set(&mut live, *slot, true),
                Op::BeginDrop => set(&mut live, 0, true),
                Op::LoadLocal(slot) | Op::TakeLocal(slot) | Op::TakeField(slot, _) => {
                    set(&mut live, *slot, true);
                }
                Op::Move(to, from) => {
                    set(&mut live, *to, false);
                    set(&mut live, *from, true);
                }
                Op::LoopStep { counter, limit, .. } => {
                    set(&mut live, *counter, true);
                    set(&mut live, *limit, true);
                }
                Op::CallMut(_, _, id) => {
                    for slot in writebacks(chunk, *id) {
                        set(&mut live, slot, false);
                    }
                }
                op => {
                    let place = places_of(chunk, op);
                    for slot in place.into_iter().flat_map(Place::slots) {
                        set(&mut live, slot, true);
                    }
                }
            }
            see(body.start + at, op, &after, &live);
            if let Some(known) = &mut at_target[at] {
                changed |= join(known, &live);
            }
        }
        if !changed {
            return;
        }
    }
}

/// Does `body` read a local that it did not set, as a task does with what it captures?
pub(crate) fn reads_from_outside(chunk: &Chunk, body: Range<usize>) -> bool {
    let highest = highest_slot(chunk, body.clone(), &[]);
    let words = usize::from(highest.unwrap_or(0)) / 64 + 1;
    let start = body.start;
    let mut reads = false;
    flow(chunk, body, &[], words, |at, _, _, before| {
        if at == start {
            reads = before.iter().any(|word| *word != 0);
        }
    });
    reads
}

/// `target` as a position within `body`.
fn local(target: u32, body: &Range<usize>) -> Option<usize> {
    let target = target as usize;
    body.contains(&target).then(|| target - body.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(ops: Vec<Op>, writebacks: Vec<Vec<(u16, u16)>>) -> Vec<usize> {
        let mut chunk = Chunk {
            ops,
            mut_writebacks: writebacks,
            ..Chunk::default()
        };
        mark_moves(&mut chunk, &Interner::new());
        let taken = chunk.ops.iter().enumerate();
        taken
            .filter(|(_, op)| matches!(op, Op::TakeLocal(_)))
            .map(|(at, _)| at)
            .collect()
    }

    #[test]
    fn the_last_read_before_a_store_or_the_end_moves() {
        let ops = vec![
            Op::LoadLocal(0),
            Op::LoadLocal(0),
            Op::Add,
            Op::StoreLocal(0),
            Op::LoadLocal(0),
            Op::Return,
        ];
        assert_eq!(moved(ops, vec![]), [1, 4]);
    }

    #[test]
    fn a_read_in_a_loop_does_not_move_what_the_next_round_reads() {
        let ops = vec![
            Op::LoadLocal(1),
            Op::StoreLocal(2),
            Op::LoadLocal(0),
            Op::JumpIfTrue(0),
            Op::LoadLocal(2),
            Op::Return,
        ];
        // Slot 1 and the condition are read again by the next round.
        assert_eq!(moved(ops, vec![]), [4]);
    }

    #[test]
    fn a_place_that_a_call_writes_back_is_free_during_the_call() {
        let ops = vec![
            Op::LoadLocal(3),
            Op::CallMut(0, 1, 0),
            Op::Pop,
            Op::LoadLocal(3),
            Op::Return,
        ];
        assert_eq!(moved(ops, vec![vec![(3, 0)]]), [0, 3]);
    }

    #[test]
    fn a_field_moves_when_it_is_replaced_next() {
        let field = SymId::from_index(7).unwrap();
        let push = |between: Op| {
            let mut chunk = Chunk {
                ops: vec![
                    Op::LoadLocal(0),
                    Op::GetField(field),
                    between,
                    Op::StoreLocal(1),
                    // `x = s.f` … `s.f = x`; without a gap it is for `places`.
                    Op::Nop,
                    Op::LoadLocal(0),
                    Op::LoadLocal(1),
                    Op::SetField(field),
                    Op::StoreLocal(0),
                    Op::LoadLocal(0),
                    Op::Return,
                ],
                ..Chunk::default()
            };
            mark_moves(&mut chunk, &Interner::new());
            matches!(chunk.ops[0], Op::TakeField(0, _))
        };
        assert!(push(Op::Neg));
        // Something in between may look at the whole value, or leave before the store.
        assert!(!push(Op::LoadLocal(0)));
        assert!(!push(Op::JumpIfFalse(9)));
        // A branch that comes back before the store is no obstacle.
        assert!(push(Op::JumpIfFalse(4)));
    }

    #[test]
    fn a_field_moves_into_the_method_that_changes_it() {
        let field = SymId::from_index(7).unwrap();
        let moves = |written_back: u16| {
            let chunk = Chunk {
                ops: vec![
                    // `@s.f.change()`: the field is in slot 1 during the call.
                    Op::LoadLocal(0),
                    Op::GetField(field),
                    Op::StoreLocal(1),
                    Op::LoadLocal(1),
                    Op::CallMut(0, 1, 0),
                    Op::LoadLocal(1),
                    Op::StoreLocal(2),
                ],
                mut_writebacks: vec![vec![(written_back, 0)]],
                ..Chunk::default()
            };
            lent_to_a_method(&chunk, &Interner::new(), 2)
        };
        assert!(moves(1));
        // Another variable gets what the method has changed.
        assert!(!moves(3));
    }

    #[test]
    fn a_global_moves_when_it_is_replaced_next() {
        let mut names = Interner::new();
        let (g, h) = (names.intern("g"), names.intern("h"));
        let (field, shown) = (names.intern("f"), names.intern("sys_time_now"));
        let at = |entry| crate::bytecode::FunctionChunk::untyped(h, None, 0, 0, entry);
        let functions = vec![at(0), at(2)];
        // Function 0 reads `g`; the code under test is function 1.
        let marked = |body: Vec<Op>| {
            let mut ops = vec![Op::LoadGlobal(g), Op::Return];
            ops.extend(body);
            ops.push(Op::Return);
            let mut chunk = Chunk {
                ops,
                functions: functions.clone(),
                ..Chunk::default()
            };
            mark_moves(&mut chunk, &names);
            chunk.ops[2].clone()
        };
        let replaced = |between: Op| marked(vec![Op::LoadGlobal(g), between, Op::StoreGlobal(g)]);
        assert!(matches!(replaced(Op::Neg), Op::TakeGlobal(_)));
        assert!(matches!(replaced(Op::LoadGlobal(h)), Op::TakeGlobal(_)));
        // Something in between may look at the global, or never come to the store.
        for between in [
            Op::LoadGlobal(g),
            Op::Call(0, 0),
            Op::CallValue(0),
            Op::Spawn(0),
            Op::CallHost(shown, 0),
            Op::JumpIfFalse(5),
        ] {
            assert!(matches!(replaced(between), Op::LoadGlobal(_)));
        }

        let push = |set: SymId| {
            marked(vec![
                Op::LoadGlobal(g),
                Op::GetField(field),
                Op::StoreLocal(0),
                Op::Nop,
                Op::LoadGlobal(g),
                Op::LoadLocal(0),
                Op::SetField(set),
                Op::StoreGlobal(g),
            ])
        };
        assert!(matches!(push(field), Op::TakeGlobalField(..)));
        assert!(matches!(push(h), Op::LoadGlobal(_)));
    }

    #[test]
    fn a_task_may_read_every_local() {
        let ops = vec![Op::LoadLocal(0), Op::Pop, Op::Spawn(0), Op::Return];
        assert_eq!(moved(ops, vec![]), Vec::<usize>::new());
    }
}
