//! Writes to nested places, in place.
//!
//! `w.bodies[i].x = v` compiles to: load `w.bodies[i]`, set `x`, then store the result back into
//! `w.bodies`, that into `w`, and `w`. The values are copied on write, and while one level is
//! being changed the levels above still hold it, so each such write would copy every array and
//! map on the way. When the VM loads a program, this pass finds the whole sequence and puts one
//! op in its place that walks to the spot and writes there. A place that a call changes, as in
//! `@w.bodies.push(b)`, is moved out before the call and put back after it.

use std::collections::HashSet;
use std::ops::Range;

use super_core::{Interner, SymId};

use crate::bytecode::{Chunk, Op};
use crate::moves::{Droppers, Jumps, Reach, comes_back, is_opaque};
use crate::value::Value;
use crate::vm::{VmResult, field_value, index_get_value, index_set_value, set_field_value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Root {
    Local(u16),
    Global(SymId),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Step {
    Field(SymId),
    /// The index was pushed on the stack where the program computed it.
    Stack,
    Local(u16),
    Const(u32),
}

/// What an op of this pass reads or writes: the steps lead from the root to the value.
#[derive(Clone, Debug)]
pub struct Place {
    pub(crate) root: Root,
    pub(crate) steps: Vec<Step>,
}

impl Place {
    /// The local slots that the ops of this place look at.
    pub(crate) fn slots(&self) -> impl Iterator<Item = u16> + '_ {
        let root = match self.root {
            Root::Local(slot) => Some(slot),
            Root::Global(_) => None,
        };
        let steps = self.steps.iter().filter_map(|step| match step {
            Step::Local(slot) => Some(*slot),
            _ => None,
        });
        root.into_iter().chain(steps)
    }
}

/// One step as it stands in the code: the ops that compute the index, then the access.
#[derive(Clone, Debug)]
struct Access {
    index: Range<usize>,
    field: Option<SymId>,
}

/// `… = value` through every level of a place, starting with the store of the value to a
/// temporary.
struct WriteBack {
    root: Root,
    steps: Vec<Access>,
    /// Position of the store to the root.
    end: usize,
}

/// Longest stretch of code searched for the load that belongs to a store.
const WINDOW: usize = 512;

struct Finder<'a> {
    chunk: &'a Chunk,
    droppers: &'a Droppers,
    ended: &'a HashSet<usize>,
    ops: &'a [Op],
    consts: &'a [Value],
    jumps: Jumps,
    writebacks: &'a [Vec<(u16, u16)>],
    reach: &'a [Reach],
    interner: &'a Interner,
}

/// Rewrite the writes to nested places in `chunk`. `ended` are the loads after which nothing reads
/// their variable.
pub(crate) fn mark_places(
    chunk: &mut Chunk,
    reach: &[Reach],
    droppers: &Droppers,
    ended: &HashSet<usize>,
    wanted: fn(bool) -> bool,
    interner: &Interner,
) {
    let finder = Finder {
        chunk,
        ops: &chunk.ops,
        consts: &chunk.consts,
        droppers,
        ended,
        jumps: Jumps::of(&chunk.ops),
        writebacks: &chunk.mut_writebacks,
        reach,
        interner,
    };
    let mut places = Vec::new();
    let mut edits: Vec<(usize, Op)> = Vec::new();
    let mut at = 0;
    while at < chunk.ops.len() {
        let found = wanted(droppers.drops[at])
            .then(|| finder.rewrite(at, &mut places, &mut edits))
            .flatten();
        at = match found {
            Some(end) => end + 1,
            None => at + 1,
        };
    }
    for (at, op) in edits {
        chunk.ops[at] = op;
    }
    chunk.places = places;
}

fn load_of(op: &Op) -> Option<Root> {
    match op {
        Op::LoadLocal(slot) => Some(Root::Local(*slot)),
        Op::LoadGlobal(name) => Some(Root::Global(*name)),
        _ => None,
    }
}

fn store_of(op: &Op) -> Option<Root> {
    match op {
        Op::StoreLocal(slot) => Some(Root::Local(*slot)),
        Op::StoreGlobal(name) => Some(Root::Global(*name)),
        _ => None,
    }
}

impl Finder<'_> {
    /// Ops that make up the index of a place and that the pass can compare.
    fn same(&self, a: &Op, b: &Op) -> bool {
        match (a, b) {
            (Op::LoadConst(a), Op::LoadConst(b)) => {
                let value = |at: &u32| self.consts.get(*at as usize);
                match (value(a), value(b)) {
                    (Some(Value::Int(a)), Some(Value::Int(b))) => a == b,
                    (Some(Value::Str(a)), Some(Value::Str(b))) => a == b,
                    _ => a == b,
                }
            }
            (Op::LoadLocal(a), Op::LoadLocal(b)) => a == b,
            (Op::LoadGlobal(a), Op::LoadGlobal(b)) | (Op::GetField(a), Op::GetField(b)) => a == b,
            (Op::AddImm(a), Op::AddImm(b))
            | (Op::SubImm(a), Op::SubImm(b))
            | (Op::MulImm(a), Op::MulImm(b)) => a == b,
            (Op::Add, Op::Add)
            | (Op::Sub, Op::Sub)
            | (Op::Mul, Op::Mul)
            | (Op::Div, Op::Div)
            | (Op::Rem, Op::Rem)
            | (Op::Neg, Op::Neg)
            | (Op::IndexGet | Op::LoadSliceUnchecked, Op::IndexGet | Op::LoadSliceUnchecked) => {
                true
            }
            _ => false,
        }
    }

    fn op(&self, at: usize) -> &Op {
        self.ops.get(at).unwrap_or(&Op::Nop)
    }

    /// Does any jump lead into `range`?
    fn entered(&self, range: Range<usize>) -> bool {
        self.jumps.enter(range)
    }

    /// Does control that is in `range` stay there up to its end, and come only from its start?
    fn contained(&self, range: &Range<usize>) -> bool {
        range.clone().all(|at| {
            self.op(at)
                .jump_target()
                .is_none_or(|t| range.start <= t as usize && t as usize <= range.end)
        }) && (range.start + 1..=range.end).all(|at| {
            self.jumps
                .sources(at)
                .is_none_or(|(first, last)| range.start <= first && last < range.end)
        })
    }

    /// The write-back that starts with the store at `at`.
    fn write_back(&self, at: usize) -> Option<WriteBack> {
        let Op::StoreLocal(held) = *self.op(at) else {
            return None;
        };
        let root = load_of(self.op(at + 1))?;
        if root == Root::Local(held) {
            return None;
        }
        let mut steps = Vec::new();
        let mut from = at + 2;
        // Operands above the container.
        let mut height = 0;
        let mut pos = from;
        loop {
            let op = self.op(pos);
            match op {
                Op::LoadLocal(slot) if *slot == held => break,
                Op::GetField(field) if height == 0 => {
                    steps.push(Access {
                        index: from..pos,
                        field: Some(*field),
                    });
                    from = pos + 1;
                }
                Op::IndexGet | Op::LoadSliceUnchecked if height == 1 => {
                    steps.push(Access {
                        index: from..pos,
                        field: None,
                    });
                    height = 0;
                    from = pos + 1;
                }
                op if self.same(op, op) => {
                    let (pops, pushes) = op.stack_effect();
                    height = usize::checked_sub(height, pops)? + pushes;
                }
                _ => return None,
            }
            pos += 1;
        }
        // A variable of the program, which keeps the value.
        if !self.ended.contains(&pos) {
            return None;
        }
        let field = match self.op(pos + 1) {
            Op::SetField(field) if height == 0 => Some(*field),
            Op::IndexSet | Op::StoreSliceUnchecked if height == 1 => None,
            _ => return None,
        };
        steps.push(Access {
            index: from..pos,
            field,
        });
        // The levels above: store, load the container, its index, the value, set.
        let mut pos = pos + 2;
        for depth in (0..steps.len() - 1).rev() {
            let Op::StoreLocal(held) = *self.op(pos) else {
                return None;
            };
            let load = at + 1..steps[depth].index.end;
            for (i, original) in load.clone().enumerate() {
                if !self.same(self.op(pos + 1 + i), self.op(original)) {
                    return None;
                }
            }
            pos += 1 + load.len();
            let set = match (self.op(pos + 1), steps[depth].field) {
                (Op::SetField(field), Some(f)) => *field == f,
                (Op::IndexSet | Op::StoreSliceUnchecked, None) => true,
                _ => false,
            };
            let loads = matches!(self.op(pos), Op::LoadLocal(slot) if *slot == held);
            if !set || !loads || !self.ended.contains(&pos) {
                return None;
            }
            pos += 2;
        }
        let whole = store_of(self.op(pos)) == Some(root) && !self.entered(at + 1..pos + 1);
        whole.then_some(WriteBack {
            root,
            steps,
            end: pos,
        })
    }

    /// Where the load of the place through `steps` starts, if it ends right before `end`.
    fn load_before(&self, write: &WriteBack, steps: usize, end: usize) -> Option<usize> {
        let mut pos = end;
        for step in write.steps[..steps].iter().rev() {
            pos = pos.checked_sub(1)?;
            let get = match (self.op(pos), step.field) {
                (Op::GetField(field), Some(f)) => *field == f,
                (Op::IndexGet | Op::LoadSliceUnchecked, None) => true,
                _ => false,
            };
            pos = pos.checked_sub(step.index.len())?;
            let index = step.index.clone().enumerate();
            if !get
                || !index
                    .into_iter()
                    .all(|(i, o)| self.same(self.op(pos + i), self.op(o)))
            {
                return None;
            }
        }
        pos = pos.checked_sub(1)?;
        (load_of(self.op(pos)) == Some(write.root) && !self.entered(pos + 1..end)).then_some(pos)
    }

    /// The steps with indexes that can be read at any time.
    fn settled(&self, steps: &[Access]) -> Option<Vec<Step>> {
        let steps = steps.iter().map(|step| match step.field {
            Some(field) => Some(Step::Field(field)),
            None if step.index.len() == 1 => match self.op(step.index.start) {
                Op::LoadLocal(slot) => Some(Step::Local(*slot)),
                Op::LoadConst(value) => Some(Step::Const(*value)),
                _ => None,
            },
            None => None,
        });
        steps.collect()
    }

    /// Does the op write to `slot`?
    fn stores(&self, op: &Op, slot: u16) -> bool {
        match op {
            Op::StoreLocal(s) | Op::Move(s, _) | Op::Release(s) => *s == slot,
            Op::LoopStep { counter, .. } => *counter == slot,
            Op::CallMut(_, _, id) => self
                .writebacks
                .get(usize::from(*id))
                .is_none_or(|pairs| pairs.iter().any(|(s, _)| *s == slot)),
            _ => false,
        }
    }

    /// May the op change `root`, or with `reads` look at it?
    fn touches(&self, op: &Op, root: Root, reads: bool) -> bool {
        match (root, op) {
            (_, Op::Spawn(_) | Op::ParEachBegin(_) | Op::Return | Op::Halt) => true,
            (Root::Local(slot), Op::LoadLocal(s) | Op::Move(_, s)) if *s == slot => reads,
            (Root::Local(slot), Op::LoopStep { limit, .. }) if *limit == slot => reads,
            (Root::Local(slot), op) => self.stores(op, slot),
            (Root::Global(global), Op::LoadGlobal(g)) => *g == global && reads,
            (Root::Global(global), Op::StoreGlobal(g)) => *g == global,
            (Root::Global(global), Op::Call(f, _) | Op::CallMut(f, _, _)) => self
                .reach
                .get(usize::from(*f))
                .is_none_or(|r| r.may_touch(global)),
            (Root::Global(_), op) => is_opaque(op, self.interner),
        }
    }

    fn stable(&self, steps: &[Step], range: Range<usize>) -> bool {
        steps.iter().all(|step| match step {
            Step::Local(slot) => !self.ops[range.clone()]
                .iter()
                .any(|op| self.stores(op, *slot)),
            _ => true,
        })
    }

    /// The load of the container that the op at `set` changes, given that `operands` more values
    /// are above it by then. Returns its first and last position.
    fn container(&self, write: &WriteBack, set: usize, operands: usize) -> Option<(usize, usize)> {
        let first = set.saturating_sub(WINDOW);
        'ends: for end in (first..=set).rev() {
            if self.touches(self.op(end), write.root, false) && end != set {
                return None;
            }
            let Some(start) = self.load_before(write, write.steps.len(), end) else {
                continue;
            };
            let range = end..set;
            if !self.contained(&range) {
                return None;
            }
            // `place.f += v` duplicates the container first.
            let from = if matches!(self.op(end), Op::Dup) {
                end + 1
            } else {
                end
            };
            // Values above the container, or above its copy.
            let mut heights: Vec<Option<usize>> = vec![None; set - from + 1];
            heights[0] = Some(usize::from(from > end));
            for at in from..set {
                let Some(height) = heights[at - from] else {
                    continue;
                };
                let (pops, pushes) = self.op(at).stack_effect();
                let Some(left) = height.checked_sub(pops) else {
                    continue 'ends;
                };
                let after = left + pushes;
                if let Some(target) = self.op(at).jump_target() {
                    let target = target as usize;
                    if target <= at {
                        return None;
                    }
                    heights[target - from] = Some(after);
                }
                if !matches!(self.op(at), Op::Jump(_) | Op::Panic) {
                    heights[at + 1 - from] = Some(after);
                }
            }
            if heights[set - from] == Some(operands) {
                return Some((start, end));
            }
        }
        None
    }

    /// Does the load at `at` go on to read a field that is not on the way to the place?
    fn beside(&self, at: usize, steps: &[Step]) -> bool {
        if load_of(self.op(at)).is_none() {
            return false;
        }
        for (step, at) in steps.iter().zip(at + 1..) {
            match (step, self.op(at)) {
                (Step::Field(on), Op::GetField(read)) if !self.entered(at..at + 1) => {
                    if on != read {
                        return true;
                    }
                }
                _ => return false,
            }
        }
        false
    }

    /// The load of the whole place that is replaced at `at`, when nothing looks at the root in
    /// between, so that the value can be moved out. Returns its first and last position.
    fn replaced(&self, write: &WriteBack, steps: &[Step], at: usize) -> Option<(usize, usize)> {
        let first = at.saturating_sub(WINDOW);
        let load = (first..at)
            .rev()
            .find(|&at| self.touches(self.op(at), write.root, true) && !self.beside(at, steps))?;
        // The load starts there.
        let length = 1 + write
            .steps
            .iter()
            .map(|step| step.index.len() + 1)
            .sum::<usize>();
        let end = load + length;
        let found = end <= at
            && self.load_before(write, write.steps.len(), end) == Some(load)
            && self.contained(&(end..at))
            && self.stable(steps, end..at)
            && (!self.droppers.drops[at]
                || comes_back(self.chunk, self.interner, end, None)
                    && !matches!(write.root, Root::Global(g) if self.droppers.may_touch(at, g)));
        found.then_some((load, end))
    }

    /// Rewrite the write-back that starts at `at`, if there is one, and return its last position.
    fn rewrite(
        &self,
        at: usize,
        places: &mut Vec<Place>,
        edits: &mut Vec<(usize, Op)>,
    ) -> Option<usize> {
        let mut add = |root, steps| {
            places.push(Place { root, steps });
            u32::try_from(places.len() - 1).ok()
        };
        // `for @xs { … }` stores the whole array after every round.
        if matches!(self.op(at), Op::IterSetIt)
            && let kept = matches!(self.op(at + 1), Op::Dup)
            && let store = at + 1 + usize::from(kept)
            && let last = store + usize::from(kept)
            && let Some(root) = store_of(self.op(store))
            && (!kept || matches!(self.op(last), Op::Pop))
            && !self.entered(at + 1..last + 1)
            && self.write_back(store).is_none()
        {
            edits.push((at, Op::PlaceSetIt(add(root, Vec::new())?)));
            edits.extend((at + 1..=last).map(|at| (at, Op::Nop)));
            return Some(last);
        }
        let write = self.write_back(at)?;
        let mut last = write.end;
        let kept = at > 0 && matches!(self.op(at - 1), Op::Dup);
        let set = at.checked_sub(1 + usize::from(kept));
        if let Some(set) = set
            && matches!(
                self.op(set),
                Op::SetField(_) | Op::IndexSet | Op::StoreSliceUnchecked | Op::IterSetIt
            )
            && !self.entered(set + 1..at + 1)
            && (!kept || matches!(self.op(last + 1), Op::Pop) && !self.entered(last + 1..last + 2))
        {
            last += usize::from(kept);
            if matches!(self.op(set), Op::IterSetIt) {
                let steps = self.settled(&write.steps)?;
                edits.push((set, Op::PlaceSetIt(add(write.root, steps)?)));
                edits.extend((set + 1..=last).map(|at| (at, Op::Nop)));
                return Some(last);
            }
            let (value, operands) = match self.op(set) {
                Op::SetField(field) => (Step::Field(*field), 1),
                _ => (Step::Stack, 2),
            };
            let (start, end) = self.container(&write, set, operands)?;
            let copied = matches!(self.op(end), Op::Dup);
            let mut steps = if copied {
                let steps = self.settled(&write.steps)?;
                if !self.stable(&steps, end..set) {
                    return None;
                }
                edits.push((end, Op::Nop));
                steps
            } else {
                // The indexes stay where they are computed; only the loads go.
                edits.push((start, Op::Nop));
                let mut pos = start + 1;
                let mut steps = Vec::new();
                for step in &write.steps {
                    pos += step.index.len();
                    edits.push((pos, Op::Nop));
                    pos += 1;
                    steps.push(step.field.map_or(Step::Stack, Step::Field));
                }
                steps
            };
            steps.push(value);
            let popped = steps.iter().filter(|s| matches!(s, Step::Stack)).count() + 1;
            let popped = u8::try_from(popped).ok()?;
            edits.push((set, Op::PlaceSet(add(write.root, steps)?, popped)));
            edits.extend((set + 1..=last).map(|at| (at, Op::Nop)));
            return Some(last);
        }
        let steps = self.settled(&write.steps)?;
        let taken = self.replaced(&write, &steps, at);
        if taken.is_none() && steps.len() == 1 {
            // Nothing to gain.
            return None;
        }
        let place = add(write.root, steps)?;
        if let Some((start, end)) = taken {
            edits.push((start, Op::PlaceTake(place)));
            edits.extend((start + 1..end).map(|at| (at, Op::Nop)));
        }
        edits.push((at, Op::PlaceSet(place, 1)));
        edits.extend((at + 1..=last).map(|at| (at, Op::Nop)));
        Some(last)
    }
}

/// A step with its index worked out.
pub(crate) enum Key {
    Field(SymId),
    At(Value),
}

/// The value one step down, if it can be changed where it is.
fn child<'v>(of: &'v mut Value, key: &Key, names: &Interner) -> Option<&'v mut Value> {
    match (of, key) {
        (
            Value::Struct { fields, .. } | Value::Sum { fields, .. } | Value::Map(fields),
            Key::Field(name),
        ) => fields.get_mut(names.resolve(*name)),
        (Value::Struct { fields, .. } | Value::Map(fields), Key::At(Value::Str(name))) => {
            fields.get_mut(name.as_str())
        }
        (Value::Array(items), Key::At(index @ Value::Int(_))) => {
            let at = usize::try_from(index.as_int()).ok()?;
            if at >= items.len() {
                return None;
            }
            items.get_mut(at)
        }
        _ => None,
    }
}

fn get(of: &Value, key: &Key, names: &Interner) -> VmResult<Value> {
    match key {
        Key::Field(name) => Ok(field_value(of.clone(), names.resolve(*name))),
        Key::At(index) => index_get_value(of.clone(), index),
    }
}

/// Store `value` at the end of `keys`.
pub(crate) fn put(of: &mut Value, keys: &[Key], value: Value, names: &Interner) -> VmResult<()> {
    let Some((key, rest)) = keys.split_first() else {
        *of = value;
        return Ok(());
    };
    if rest.is_empty() {
        return match key {
            Key::Field(name) => set_field_value(of, names.resolve(*name), value),
            Key::At(index) => index_set_value(of, index, value),
        };
    }
    if let Some(next) = child(of, key, names) {
        return put(next, rest, value, names);
    }
    // Elements that are not stored as values of their own, and errors.
    let mut next = get(of, key, names)?;
    put(&mut next, rest, value, names)?;
    put(of, std::slice::from_ref(key), next, names)
}

/// Move the value at the end of `keys` out.
pub(crate) fn take(of: &mut Value, keys: &[Key], names: &Interner) -> VmResult<Value> {
    let Some((key, rest)) = keys.split_first() else {
        return Ok(std::mem::take(of));
    };
    if let Some(next) = child(of, key, names) {
        return take(next, rest, names);
    }
    let mut next = get(of, key, names)?;
    take(&mut next, rest, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: u16 = 0;

    fn names() -> (Interner, SymId, SymId, SymId) {
        let mut names = Interner::new();
        let (a, b, c) = (names.intern("a"), names.intern("b"), names.intern("c"));
        (names, a, b, c)
    }

    /// The ops that are left of `ops`, and how many operands each place has.
    fn marked(mut ops: Vec<Op>, names: &Interner) -> Vec<Op> {
        ops.push(Op::Return);
        let mut chunk = Chunk {
            ops,
            consts: vec![Value::Int(0), Value::Int(0), Value::Int(1)],
            ..Chunk::default()
        };
        let droppers = Droppers {
            drops: vec![false; chunk.ops.len()],
            ..Droppers::default()
        };
        let ended = (0..chunk.ops.len()).collect();
        mark_places(&mut chunk, &[], &droppers, &ended, |_| true, names);
        chunk.ops.retain(|op| !matches!(op, Op::Nop));
        chunk.ops
    }

    /// `root.a.b = <the value on the stack>`, through temporaries 8 and 9.
    fn store(a: SymId, b: SymId) -> Vec<Op> {
        vec![
            Op::StoreLocal(8),
            Op::LoadLocal(ROOT),
            Op::GetField(a),
            Op::LoadLocal(8),
            Op::SetField(b),
            Op::StoreLocal(9),
            Op::LoadLocal(ROOT),
            Op::LoadLocal(9),
            Op::SetField(a),
            Op::StoreLocal(ROOT),
        ]
    }

    fn change(a: SymId, b: SymId, between: Vec<Op>) -> Vec<Op> {
        let load = [Op::LoadLocal(ROOT), Op::GetField(a), Op::GetField(b)];
        load.into_iter().chain(between).chain(store(a, b)).collect()
    }

    #[test]
    fn a_replaced_value_moves_out_and_back() {
        let (names, a, b, c) = names();
        let ops = marked(change(a, b, vec![Op::Neg]), &names);
        assert!(
            matches!(
                ops[..],
                [Op::PlaceTake(_), Op::Neg, Op::PlaceSet(_, 1), Op::Return]
            ),
            "{ops:?}"
        );
        // Another field may be read meanwhile.
        let beside = vec![Op::LoadLocal(ROOT), Op::GetField(c), Op::Add];
        assert!(matches!(
            marked(change(a, b, beside), &names)[0],
            Op::PlaceTake(_)
        ));
        for between in [
            // What surrounds it may not, nor may it be left behind empty.
            vec![Op::LoadLocal(ROOT), Op::GetField(a), Op::Add],
            vec![Op::LoadLocal(ROOT), Op::Add],
            vec![Op::Return, Op::LoadConst(0)],
            vec![Op::Spawn(0), Op::Add],
            vec![Op::Dup, Op::JumpIfFalse(17)],
        ] {
            let ops = marked(change(a, b, between), &names);
            assert!(matches!(ops[0], Op::LoadLocal(ROOT)), "{ops:?}");
        }
    }

    #[test]
    fn an_element_is_set_where_it_is() {
        let (names, a, ..) = names();
        // `root.a[0][<slot 1>] = <slot 2>`; the constant 0 has two numbers.
        let set = |value: Vec<Op>, second: u32| {
            let load = [
                Op::LoadLocal(ROOT),
                Op::GetField(a),
                Op::LoadConst(0),
                Op::IndexGet,
                Op::LoadLocal(1),
            ];
            let store = [
                Op::IndexSet,
                Op::Dup,
                Op::StoreLocal(8),
                Op::LoadLocal(ROOT),
                Op::GetField(a),
                Op::LoadConst(second),
                Op::LoadLocal(8),
                Op::IndexSet,
                Op::StoreLocal(9),
                Op::LoadLocal(ROOT),
                Op::LoadLocal(9),
                Op::SetField(a),
                Op::StoreLocal(ROOT),
                Op::Pop,
            ];
            marked(load.into_iter().chain(value).chain(store).collect(), &names)
        };
        let ops = set(vec![Op::LoadLocal(2)], 1);
        assert!(
            matches!(
                ops[..],
                [
                    Op::LoadConst(0),
                    Op::LoadLocal(1),
                    Op::LoadLocal(2),
                    Op::PlaceSet(_, 3),
                    Op::Return
                ]
            ),
            "{ops:?}"
        );
        // The value may look at the whole, but not change it, and the place must be the same.
        let reads = set(vec![Op::LoadLocal(ROOT)], 1);
        assert!(matches!(reads[3], Op::PlaceSet(_, 3)));
        let stores = vec![Op::LoadLocal(2), Op::Dup, Op::StoreLocal(ROOT)];
        assert!(matches!(set(stores, 1)[0], Op::LoadLocal(ROOT)));
        assert!(matches!(
            set(vec![Op::LoadLocal(2)], 2)[0],
            Op::LoadLocal(ROOT)
        ));
    }
}
