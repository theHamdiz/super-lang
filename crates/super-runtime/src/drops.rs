//! Which code handles values that have to be dropped.
//!
//! A value whose type declares `Drop` carries a guard, and whoever lets go of the last copy runs
//! `drop`. That moment is part of what a program does, so variables which may hold such a value
//! are released where their block ends ([`Op::Release`]), not whenever they are last read. This
//! pass finds those variables: it follows every such value from the literal that makes it
//! through locals, calls, fields, globals, closures, channels and lists.
//!
//! It works on the whole program at once. A variable, a field name or a global counts as holding
//! such a value when any code stores one there. All other code stays exactly as it was: a
//! function that is called both with such values and without them, as `push` of lists is, becomes
//! two, and the callers that have none keep the plain one.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super_core::traits::same_core_trait;
use super_core::{Interner, SymId};
use super_frontend::sema::{TypeKind, TypedModule};

use crate::bytecode::{CTag, Chunk, DropKind, Drops, Op};
use crate::compiler::{Entries, MODULE_LEVEL};
use crate::value::Value;

/// What the pass knows about a value besides that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Is {
    /// There is no value yet.
    #[default]
    Nothing,
    Number,
    Text,
    Anything,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Fact {
    is: Is,
    /// It may be a value with a `drop` method, or hold one.
    drops: bool,
    /// The constant that it is.
    constant: Option<u32>,
}

impl Fact {
    const NUMBER: Self = Self::of(Is::Number);
    const TEXT: Self = Self::of(Is::Text);

    const fn of(is: Is) -> Self {
        Self {
            is,
            drops: false,
            constant: None,
        }
    }

    fn any(drops: bool) -> Self {
        Self {
            drops,
            ..Self::of(Is::Anything)
        }
    }

    fn join(self, other: Self) -> Self {
        let is = match (self.is, other.is) {
            (Is::Nothing, is) | (is, Is::Nothing) => is,
            (a, b) if a == b => a,
            _ => Is::Anything,
        };
        Self {
            is,
            drops: self.drops || other.drops,
            constant: self.constant.filter(|c| other.constant == Some(*c)),
        }
    }
}

/// The operands and iterators before an op.
#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    stack: Vec<Fact>,
    iters: Vec<bool>,
}

/// One function, or the code outside of functions.
#[derive(Default)]
struct Body {
    entries: Vec<usize>,
    reached: bool,
    slots: Vec<Fact>,
    result: Fact,
    drops: bool,
}

struct Taint<'a> {
    chunk: &'a Chunk,
    names: &'a Interner,
    typed: &'a TypedModule,
    /// The functions, the code outside of them, and the functions again as they are when an
    /// argument may be such a value.
    bodies: Vec<Body>,
    /// The bodies that each op was found in: as it is, and in the second version.
    owners: [Vec<Option<usize>>; 2],
    /// `drop` of each type that declares `Drop`.
    methods: HashMap<SymId, u16>,
    globals: HashSet<SymId>,
    /// Every global may hold such a value.
    any_global: bool,
    fields: HashSet<String>,
    /// Such a value was stored under a name that is not known here.
    any_field: bool,
    channels: bool,
    cells: bool,
    /// Functions that are used as values.
    values: BTreeSet<usize>,
    /// Those of them that may be called with such a value.
    called_with: BTreeSet<usize>,
    /// Where the code is of each function that may become two.
    code: Vec<Option<std::ops::Range<usize>>>,
    /// Calls that run the second version, each with the body that it is in.
    with_drops: HashSet<(usize, usize)>,
    /// Literals and lists that hold such a value or are one.
    literals: BTreeSet<usize>,
    /// The host may call any function.
    open: bool,
    changed: bool,
}

/// What the pass writes into the chunk.
pub(crate) struct Marks {
    drops: Drops,
    functions: Vec<Mark>,
    /// `Release` ops to take out.
    idle: Vec<usize>,
    /// Functions of which there have to be two, with what is different in the second.
    second: Vec<Second>,
    /// Calls of the second version: the op, and the function.
    calls: Vec<(usize, usize)>,
}

struct Mark {
    drops: bool,
    captures: Option<Vec<u16>>,
}

struct Second {
    function: usize,
    /// Where its code is.
    code: std::ops::Range<usize>,
    mark: Mark,
    idle: Vec<usize>,
    calls: Vec<(usize, usize)>,
}

/// `drop` of each type that declares `Drop`.
pub(crate) fn methods(chunk: &Chunk, names: &Interner, typed: &TypedModule) -> Vec<(SymId, u16)> {
    let declares = |traits: &Vec<SymId>| {
        traits
            .iter()
            .any(|t| same_core_trait(names.resolve(*t), "Drop"))
    };
    let method = |(f, at): (&crate::bytecode::FunctionChunk, u16)| {
        let owner = f.owner.filter(|_| names.resolve(f.name) == "drop")?;
        let declared = typed.impls.get(&owner).is_some_and(declares);
        declared.then_some((owner, at))
    };
    chunk.functions.iter().zip(0..).filter_map(method).collect()
}

impl Marks {
    /// `None` when no code that can run makes a value with a `drop` method, but for the types in
    /// `plain`.
    pub fn of(
        chunk: &Chunk,
        names: &Interner,
        typed: &TypedModule,
        entries: Entries,
        plain: &HashSet<SymId>,
    ) -> Option<Self> {
        let methods: HashMap<_, _> = (self::methods(chunk, names, typed).into_iter())
            .filter(|(name, _)| !plain.contains(name))
            .collect();
        if methods.is_empty() {
            return None;
        }
        let of_functions = |reached: bool| {
            chunk.functions.iter().map(move |f| Body {
                entries: vec![f.entry as usize],
                reached,
                ..Body::default()
            })
        };
        let mut bodies: Vec<Body> = of_functions(entries == Entries::Any).collect();
        bodies.push(Body {
            entries: [0]
                .into_iter()
                .chain(chunk.tests.iter().map(|t| t.entry as usize))
                .collect(),
            reached: true,
            ..Body::default()
        });
        bodies.extend(of_functions(false));
        let mut taint = Taint {
            chunk,
            names,
            typed,
            bodies,
            owners: [vec![None; chunk.ops.len()], vec![None; chunk.ops.len()]],
            methods,
            globals: HashSet::new(),
            any_global: false,
            fields: HashSet::new(),
            any_field: false,
            channels: false,
            cells: false,
            values: BTreeSet::new(),
            called_with: BTreeSet::new(),
            code: codes(chunk),
            with_drops: HashSet::new(),
            literals: BTreeSet::new(),
            open: entries == Entries::Any,
            changed: true,
        };
        while std::mem::take(&mut taint.changed) {
            for body in 0..taint.bodies.len() {
                if taint.bodies[body].reached {
                    taint.walk(body);
                }
            }
            taint.enter_from_outside();
        }
        taint.finish()
    }

    pub fn apply(self, chunk: &mut Chunk) {
        for at in self.idle {
            chunk.ops[at] = Op::Nop;
        }
        for (f, mark) in chunk.functions.iter_mut().zip(self.functions) {
            f.drops = mark.drops;
            f.captures = mark.captures;
        }
        chunk.drops = self.drops;
        let first = chunk.functions.len();
        let places: HashMap<usize, u16> = (self.second.iter().zip(first as u16..))
            .map(|(second, place)| (second.function, place))
            .collect();
        for kind in &mut chunk.drops.kinds {
            if let Some(place) = kind.function.and_then(|f| places.get(&usize::from(f))) {
                Arc::make_mut(kind).function = Some(*place);
            }
        }
        let redirect = |op: &mut Op, function: usize| {
            let Some(place) = places.get(&function) else {
                return;
            };
            match op {
                Op::Call(f, _)
                | Op::CallMut(f, _, _)
                | Op::MakeFn(f)
                | Op::MakeClosure(f, _)
                | Op::Spawn(f) => *f = *place,
                _ => unreachable!("a call"),
            }
        };
        for (at, function) in self.calls {
            redirect(&mut chunk.ops[at], function);
        }
        // The code outside of functions stays the last.
        let Some(Op::Jump(top)) = chunk.ops.first() else {
            debug_assert!(self.second.is_empty());
            return;
        };
        let top = *top as usize;
        let mut at = top;
        let mut code = Vec::new();
        let mut spans = Vec::new();
        for second in self.second {
            let from = second.code.start;
            let mut f = chunk.functions[second.function].clone();
            f.entry = (f.entry as usize - from + at) as u32;
            f.drops = second.mark.drops;
            f.captures = second.mark.captures;
            chunk.functions.push(f);
            let moved = |pc: u32| (pc as usize - from + at) as u32;
            let mut ops = chunk.ops[second.code.clone()].to_vec();
            for idle in second.idle {
                ops[idle - from] = Op::Nop;
            }
            for (call, function) in second.calls {
                redirect(&mut ops[call - from], function);
            }
            for target in ops.iter_mut().filter_map(Op::jump_target_mut) {
                *target = moved(*target);
            }
            let inside = |pc: &u32| second.code.contains(&(*pc as usize));
            spans.push((at as u32, chunk.span_at(from).unwrap_or_default()));
            let runs = chunk.spans.iter().filter(|(pc, _)| inside(pc));
            spans.extend(runs.map(|(pc, span)| (moved(*pc), *span)));
            code.push((second.code, at));
            at += ops.len();
            // Kept apart until all are made, so that no position moves meanwhile.
            chunk.ops.extend(ops);
        }
        let added = at - top;
        if added == 0 {
            return;
        }
        let end = chunk.ops.len() - added;
        chunk.ops[top..].rotate_right(added);
        let later = |pc: &mut u32| {
            if *pc as usize >= top {
                *pc += added as u32;
            }
        };
        chunk.ops[0] = Op::Jump((top + added) as u32);
        for op in &mut chunk.ops[top + added..] {
            op.jump_target_mut().into_iter().for_each(later);
        }
        let both = |pcs: &mut Vec<u32>| {
            pcs.iter_mut().for_each(later);
            for (from, to) in &code {
                let inside = |pc: &&u32| from.contains(&(**pc as usize));
                let more: Vec<u32> = pcs.iter().filter(inside).copied().collect();
                pcs.extend(
                    more.iter()
                        .map(|pc| (*pc as usize - from.start + to) as u32),
                );
            }
            pcs.sort_unstable();
        };
        both(&mut chunk.reports);
        both(&mut chunk.open_stores);
        let births = std::mem::take(&mut chunk.escape_birth);
        for region in births
            .iter()
            .map(|(_, region)| *region)
            .collect::<BTreeSet<_>>()
        {
            let of_region = births.iter().filter(|(_, r)| *r == region);
            let mut pcs = of_region.map(|(pc, _)| *pc).collect();
            both(&mut pcs);
            chunk
                .escape_birth
                .extend(pcs.into_iter().map(|pc| (pc, region)));
        }
        chunk.escape_birth.sort_unstable();
        // Lambdas of the code outside of functions come after it.
        for function in &mut chunk.functions[..first] {
            later(&mut function.entry);
            for (from, to) in &mut function.live_intervals {
                later(from);
                later(to);
            }
        }
        for test in &mut chunk.tests {
            later(&mut test.entry);
        }
        for note in &mut chunk.opt_notes {
            later(&mut note.at);
        }
        let split = chunk.spans.partition_point(|(pc, _)| (*pc as usize) < top);
        // The run that reaches over the place where the copies come in goes on after them.
        if end > top
            && chunk
                .spans
                .get(split)
                .is_none_or(|(pc, _)| *pc as usize > top)
        {
            let span = chunk.span_at(top).unwrap_or_default();
            chunk.spans.insert(split, (top as u32, span));
        }
        for (pc, _) in &mut chunk.spans[split..] {
            later(pc);
        }
        chunk.spans.splice(split..split, spans);
        let mut uses = Vec::new();
        for (function, services) in &chunk.uses {
            if let Some(place) = places.get(&usize::from(*function)) {
                uses.push((*place, *services));
            }
        }
        chunk.uses.extend(uses);
    }
}

impl Taint<'_> {
    fn note(&mut self, into: Place, fact: Fact) {
        let known = match into {
            Place::Slot(body, slot) => {
                let slots = &mut self.bodies[body].slots;
                if slots.len() <= slot {
                    slots.resize(slot + 1, Fact::default());
                }
                &mut slots[slot]
            }
            Place::Result(body) => &mut self.bodies[body].result,
        };
        let fact = Fact {
            constant: None,
            ..fact
        };
        let joined = known.join(fact);
        self.changed |= joined != *known;
        *known = joined;
    }

    fn flag(changed: &mut bool, flag: &mut bool, on: bool) {
        *changed |= on && !*flag;
        *flag |= on;
    }

    fn reach(&mut self, body: usize) {
        let body = &mut self.bodies[body];
        Self::flag(&mut self.changed, &mut body.reached, true);
    }

    /// The body of `function` when it gets such a value or not.
    fn version(&self, function: usize, drops: bool) -> usize {
        match drops && !self.open && self.code[function].is_some() {
            true => self.chunk.functions.len() + 1 + function,
            false => function,
        }
    }

    /// The body of a function that is used as a value.
    fn value(&self, function: usize) -> usize {
        self.version(function, self.called_with.contains(&function))
    }

    /// The function that `body` belongs to, if it is one.
    fn function(&self, body: usize) -> Option<usize> {
        let functions = self.chunk.functions.len();
        match body {
            _ if body < functions => Some(body),
            _ => body.checked_sub(functions + 1),
        }
    }

    /// Is `body` the second version of its function?
    fn is_second(&self, body: usize) -> bool {
        body > self.chunk.functions.len()
    }

    fn slot(&self, body: usize, slot: u16) -> Fact {
        let known = self.bodies[body].slots.get(usize::from(slot)).copied();
        known.unwrap_or_default()
    }

    /// `function` gets `args` as its parameters from `first` on. Returns the body that runs.
    fn enter(&mut self, function: usize, first: usize, args: &[Fact]) -> usize {
        let args: Vec<Fact> = (args.iter().enumerate())
            .map(|(at, arg)| {
                let tag = self.chunk.functions[function].param_tags.get(first + at);
                match tag {
                    Some(CTag::I64 | CTag::F64 | CTag::Bool) => Fact::NUMBER,
                    Some(CTag::Str) => Fact::TEXT,
                    _ => *arg,
                }
            })
            .collect();
        let drops = args.iter().any(|arg| arg.drops);
        let body = match self.values.contains(&function) {
            // Who calls it does not know which of two it is.
            true => {
                self.changed |= drops && self.called_with.insert(function);
                self.value(function)
            }
            false => self.version(function, drops),
        };
        self.reach(body);
        for (at, arg) in args.into_iter().enumerate() {
            self.note(Place::Slot(body, first + at), arg);
        }
        body
    }

    /// The op `at` of `body` runs the body `to`, or makes a value that does.
    fn note_call(&mut self, body: usize, at: usize, to: usize) {
        if self.is_second(to) {
            self.changed |= self.with_drops.insert((body, at));
        }
    }

    /// `function` is used as a value.
    fn note_value(&mut self, function: usize) {
        if self.values.insert(function) {
            self.changed = true;
            // Calls before this one may have had such an argument.
            if self.bodies[self.version(function, true)].reached {
                self.called_with.insert(function);
            }
        }
        self.reach(self.value(function));
    }

    /// Calls that are not in the code.
    fn enter_from_outside(&mut self) {
        let made: Vec<SymId> = (self.literals.iter())
            .filter_map(|at| match &self.chunk.ops[*at] {
                Op::MakeStruct(Some(name), _) | Op::MakeSum { name, .. } => Some(*name),
                _ => None,
            })
            .collect();
        for name in made {
            if let Some(&method) = self.methods.get(&name) {
                self.enter(usize::from(method), 0, &[Fact::any(true)]);
            }
        }
        if !self.open {
            return;
        }
        // What one function returns to the host may be an argument of the next.
        let functions = self.chunk.functions.len();
        let drops = self.bodies[..functions].iter().any(|b| b.result.drops);
        for f in 0..functions {
            let arity = usize::from(self.chunk.functions[f].arity);
            self.enter(f, 0, &vec![Fact::any(drops); arity]);
            if self.names.resolve(self.chunk.functions[f].name) == MODULE_LEVEL {
                let drops = self.bodies[f].result.drops;
                Self::flag(&mut self.changed, &mut self.any_global, drops);
            }
        }
    }

    /// Follow the values through one body.
    fn walk(&mut self, body: usize) {
        let mut before: HashMap<usize, State> = HashMap::new();
        let mut todo = Vec::new();
        for entry in self.bodies[body].entries.clone() {
            before.insert(entry, State::default());
            todo.push(entry);
        }
        while let Some(at) = todo.pop() {
            let Some(op) = self.chunk.ops.get(at) else {
                continue;
            };
            self.owners[usize::from(self.is_second(body))][at] = Some(body);
            let mut state = before[&at].clone();
            let drops = state.stack.iter().any(|f| f.drops) || state.iters.contains(&true);
            self.step(body, at, op, &mut state);
            let drops = drops || state.stack.iter().any(|f| f.drops);
            Self::flag(&mut self.changed, &mut self.bodies[body].drops, drops);
            let ends = matches!(op, Op::Jump(_) | Op::Return | Op::Halt | Op::Panic);
            let next = (!ends).then_some(at + 1);
            let target = op.jump_target().map(|t| t as usize);
            for to in next.into_iter().chain(target) {
                let mut arriving = state.clone();
                if Some(to) == target && matches!(op, Op::IterNext(_)) {
                    arriving.iters.pop();
                }
                match before.get_mut(&to) {
                    None => {
                        before.insert(to, arriving);
                        todo.push(to);
                    }
                    Some(known) => {
                        let facts = known.stack.iter().zip(&arriving.stack);
                        let stack: Vec<_> = facts.map(|(a, b)| a.join(*b)).collect();
                        let iters = known.iters.iter().zip(&arriving.iters);
                        let iters: Vec<_> = iters.map(|(a, b)| *a || *b).collect();
                        let joined = State { stack, iters };
                        if joined != *known {
                            *known = joined;
                            todo.push(to);
                        }
                    }
                }
            }
        }
    }

    /// `value` is stored under a name.
    fn field(&mut self, name: Fact, value: Fact) {
        if !value.drops || name.is == Is::Number {
            return;
        }
        let constant = name
            .constant
            .and_then(|c| self.chunk.consts.get(c as usize));
        match constant {
            Some(Value::Str(name)) => self.changed |= self.fields.insert(name.to_string()),
            _ => Self::flag(&mut self.changed, &mut self.any_field, true),
        }
    }

    fn step(&mut self, body: usize, at: usize, op: &Op, state: &mut State) {
        let (pops, pushes) = op.stack_effect();
        let args = state
            .stack
            .split_off(state.stack.len().saturating_sub(pops));
        let any = args.iter().any(|f| f.drops);
        let top = args.last().copied().unwrap_or_default();
        let result = match op {
            Op::LoadConst(c) => Fact {
                constant: Some(*c),
                ..match self.chunk.consts.get(*c as usize) {
                    Some(Value::Int(_) | Value::Float(_) | Value::Bool(_)) => Fact::NUMBER,
                    Some(Value::Str(_)) => Fact::TEXT,
                    _ => Fact::any(false),
                }
            },
            Op::LoadLocal(slot) => self.slot(body, *slot),
            Op::StoreLocal(slot) => {
                self.note(Place::Slot(body, usize::from(*slot)), top);
                return;
            }
            Op::Move(to, from) => {
                let value = self.slot(body, *from);
                self.note(Place::Slot(body, usize::from(*to)), value);
                return;
            }
            Op::LoadGlobal(name) => Fact::any(self.any_global || self.globals.contains(name)),
            Op::StoreGlobal(name) => {
                self.changed |= any && self.globals.insert(*name);
                return;
            }
            Op::MakeStruct(..) | Op::MakeSum { .. } | Op::MakeMap(_) => {
                for [name, value] in args.as_chunks().0 {
                    self.field(*name, *value);
                }
                let own = match op {
                    Op::MakeStruct(Some(name), _) | Op::MakeSum { name, .. } => {
                        self.methods.contains_key(name)
                    }
                    _ => false,
                };
                if own || any {
                    self.changed |= self.literals.insert(at);
                }
                Fact::any(own || any)
            }
            Op::MakeArray(_) => {
                if any {
                    self.changed |= self.literals.insert(at);
                }
                Fact::any(any)
            }
            Op::GetField(name) => {
                let name = self.names.resolve(*name);
                Fact::any(any && (self.any_field || self.fields.contains(name)))
            }
            Op::SetField(name) => {
                if top.drops {
                    let name = self.names.resolve(*name).to_owned();
                    self.changed |= self.fields.insert(name);
                }
                Fact::any(any)
            }
            Op::IndexSet | Op::StoreSliceUnchecked => {
                self.field(args[1], top);
                Fact::any(any)
            }
            Op::Call(f, _) => {
                let f = self.enter(usize::from(*f), 0, &args);
                self.note_call(body, at, f);
                self.bodies[f].result
            }
            Op::CallMut(f, _, id) => {
                let f = self.enter(usize::from(*f), 0, &args);
                self.note_call(body, at, f);
                let pairs = self.chunk.mut_writebacks.get(usize::from(*id));
                for (slot, param) in pairs.into_iter().flatten() {
                    let value = self.slot(f, *param);
                    self.note(Place::Slot(body, usize::from(*slot)), value);
                }
                self.bodies[f].result
            }
            Op::MakeFn(f) => {
                self.note_value(usize::from(*f));
                self.note_call(body, at, self.value(usize::from(*f)));
                Fact::any(false)
            }
            Op::MakeClosure(f, _) => {
                self.note_value(usize::from(*f));
                let f = self.enter(usize::from(*f), 0, &args);
                self.note_call(body, at, f);
                Fact::any(any)
            }
            Op::CallValue(_) => {
                let args = &args[1..];
                let mut result = Fact::any(false);
                for f in self.values.clone() {
                    // Captured values come first.
                    let arity = usize::from(self.chunk.functions[f].arity);
                    if let Some(first) = arity.checked_sub(args.len()) {
                        self.enter(f, first, args);
                    }
                    result = result.join(self.bodies[self.value(f)].result);
                }
                Fact::any(result.drops)
            }
            Op::Spawn(f) => {
                let slots = self.bodies[body].slots.clone();
                let f = self.version(usize::from(*f), slots.iter().any(|f| f.drops));
                self.reach(f);
                self.note_call(body, at, f);
                for (slot, value) in slots.into_iter().enumerate() {
                    self.note(Place::Slot(f, slot), value);
                }
                Fact::any(self.bodies[f].result.drops)
            }
            Op::CallHost(name, _) => {
                let name = self.names.resolve(*name);
                let bare = crate::traits::bare_name(name);
                Self::flag(
                    &mut self.changed,
                    &mut self.any_field,
                    any && bare == "__group",
                );
                Fact::any(any && !only_looks(bare))
            }
            Op::ChanSend => {
                Self::flag(&mut self.changed, &mut self.channels, top.drops);
                Fact::any(false)
            }
            Op::ChanNew | Op::ChanRecv | Op::ChanTryRecv | Op::SelectWhen(_) => {
                Fact::any(self.channels)
            }
            Op::SharedNew | Op::SharedAdd => {
                Self::flag(&mut self.changed, &mut self.cells, top.drops);
                Fact::any(self.cells)
            }
            Op::SharedLoad => Fact::any(self.cells),
            Op::Return => {
                self.note(Place::Result(body), top);
                return;
            }
            Op::IterBegin => {
                state.iters.push(any);
                return;
            }
            Op::IterPop => {
                state.iters.pop();
                return;
            }
            Op::PushIt => Fact::any(state.iters.last() == Some(&true)),
            Op::IterSetIt => {
                let Some(iter) = state.iters.last_mut() else {
                    return state.stack.push(Fact::any(any));
                };
                *iter |= any;
                Fact::any(*iter)
            }
            Op::Dup => state.stack.last().copied().unwrap_or_default(),
            Op::Hold(held, absent) => match held {
                super_core::Held::Named(_) => top,
                super_core::Held::Str if !absent => Fact::TEXT,
                _ if !absent => Fact::NUMBER,
                _ => Fact::any(false),
            },
            // Text swallows what is added to it, and lists come together.
            Op::Add => match (args.first().map(|f| f.is), top.is) {
                (Some(Is::Text), _) | (_, Is::Text) => Fact::TEXT,
                (Some(Is::Number), Is::Number) => Fact::NUMBER,
                _ => Fact::any(any),
            },
            Op::OrElse | Op::Await | Op::IndexGet | Op::LoadSliceUnchecked => Fact::any(any),
            Op::Fail | Op::Print | Op::MakeRange | Op::ChanClose => Fact::any(false),
            _ => Fact::NUMBER,
        };
        for _ in 0..pushes {
            state.stack.push(result);
        }
    }

    fn finish(self) -> Option<Marks> {
        if self.literals.is_empty() {
            return None;
        }
        let made: BTreeSet<(SymId, Option<(u32, SymId)>)> = (self.literals.iter())
            .filter_map(|at| match &self.chunk.ops[*at] {
                Op::MakeStruct(Some(name), _) => Some((*name, None)),
                Op::MakeSum {
                    name, variant, tag, ..
                } => Some((*name, Some((*tag, *variant)))),
                _ => None,
            })
            .collect();
        let text = |name: SymId| self.names.resolve(name).to_owned();
        let kinds = made.into_iter().map(|(name, variant)| {
            let fields = self.field_order(name, variant.map(|(_, name)| name));
            Arc::new(DropKind {
                name,
                label: text(name),
                variant: variant.map(|(tag, name)| (tag, text(name))),
                function: self.methods.get(&name).copied(),
                fields: fields.into_iter().map(text).collect(),
            })
        });
        let stored = self.chunk.ops.iter().filter_map(|op| match op {
            Op::StoreGlobal(name) | Op::LoadGlobal(name) => Some(*name),
            _ => None,
        });
        let globals = stored.filter(|name| self.any_global || self.globals.contains(name));
        let main = self.chunk.functions.len();
        let drops = Drops {
            kinds: kinds.collect(),
            globals: globals.collect::<BTreeSet<_>>().into_iter().collect(),
            top_level: self.bodies[main].drops,
        };
        let (mut functions, mut second) = (Vec::new(), Vec::new());
        // A function that only runs with such values stays one.
        let mut only = BTreeSet::new();
        let runs = self.running();
        for f in 0..main {
            let other = self.version(f, true);
            let runs = (runs.contains(&f), runs.contains(&other));
            match (runs, self.code[f].clone()) {
                ((true, true), Some(code)) if other != f => {
                    functions.push(self.mark(f));
                    second.push((f, code, self.mark(other)));
                }
                ((false, true), _) => {
                    only.insert(f);
                    functions.push(self.mark(other));
                }
                _ => functions.push(self.mark(f)),
            }
        }
        let all = 0..self.chunk.ops.len();
        let body_of = |f: usize| match only.contains(&f) {
            true => self.version(f, true),
            false => f,
        };
        let (idle, calls) = self.changes(all, |at| {
            let function = self.owners[0][at].or(self.owners[1][at])?;
            Some(self.function(function).map_or(main, body_of))
        });
        let second = second.into_iter().map(|(function, code, mark)| {
            let body = self.version(function, true);
            let (idle, calls) = self.changes(code.clone(), |_| Some(body));
            Second {
                function,
                code,
                mark,
                idle,
                calls,
            }
        });
        Some(Marks {
            drops,
            functions,
            idle,
            second: second.collect(),
            calls,
        })
    }

    /// The bodies that can run. Before all was known, a call may have been taken for one of the
    /// other version.
    fn running(&self) -> BTreeSet<usize> {
        let main = self.chunk.functions.len();
        if self.open {
            return (0..main).collect();
        }
        let mut calls: HashMap<usize, Vec<usize>> = HashMap::new();
        for owners in &self.owners {
            for (at, owner) in owners.iter().enumerate() {
                let Some(body) = owner else { continue };
                if let Op::Call(f, _)
                | Op::CallMut(f, _, _)
                | Op::MakeFn(f)
                | Op::MakeClosure(f, _)
                | Op::Spawn(f) = &self.chunk.ops[at]
                {
                    let drops = self.with_drops.contains(&(*body, at));
                    let to = self.version(usize::from(*f), drops);
                    calls.entry(*body).or_default().push(to);
                }
            }
        }
        let dropped = self.methods.values();
        let mut todo: Vec<usize> = dropped
            .map(|f| self.version(usize::from(*f), true))
            .collect();
        todo.push(main);
        let mut runs = BTreeSet::new();
        while let Some(body) = todo.pop() {
            if runs.insert(body) {
                todo.extend(calls.get(&body).into_iter().flatten());
            }
        }
        runs
    }

    /// The ops of `code` that do nothing in the body that `body` says, and its calls.
    fn changes(
        &self,
        code: std::ops::Range<usize>,
        body: impl Fn(usize) -> Option<usize>,
    ) -> (Vec<usize>, Vec<(usize, usize)>) {
        let (mut idle, mut calls) = (Vec::new(), Vec::new());
        let mut owner = None;
        for at in code {
            // What follows a panic never runs, and has no owner of its own.
            owner = body(at).or(owner);
            let op = &self.chunk.ops[at];
            match op {
                Op::Release(slot) if !owner.is_some_and(|b| self.slot(b, *slot).drops) => {
                    idle.push(at);
                }
                Op::Call(f, _)
                | Op::CallMut(f, _, _)
                | Op::MakeFn(f)
                | Op::MakeClosure(f, _)
                | Op::Spawn(f)
                    if owner.is_some_and(|b| self.with_drops.contains(&(b, at))) =>
                {
                    calls.push((at, usize::from(*f)));
                }
                _ => {}
            }
        }
        (idle, calls)
    }

    fn mark(&self, body: usize) -> Mark {
        let own = &self.bodies[body];
        let mut slots = own.slots.iter().chain([&own.result]);
        let function = self.function(body).expect("a function");
        let captures = self.chunk.functions[function].captures.as_ref();
        let captures = captures.map(|captures| {
            let reads = self.reads(body);
            let read = captures.iter().filter(|slot| reads.contains(slot));
            read.copied().collect()
        });
        Mark {
            drops: own.drops || slots.any(|f| f.drops),
            captures,
        }
    }

    fn field_order(&self, name: SymId, variant: Option<SymId>) -> Vec<SymId> {
        let types = [&self.typed.structs, &self.typed.sums];
        let ty = types.into_iter().find_map(|of| of.get(&name));
        match (ty.map(|ty| self.typed.types.get_type(*ty)), variant) {
            (Some(TypeKind::Struct { fields, .. }), None) => {
                fields.iter().map(|f| f.name).collect()
            }
            (Some(TypeKind::Sum { variants, .. }), Some(variant)) => {
                let variant = variants.iter().find(|v| v.name == variant);
                let fields = variant.into_iter().flat_map(|v| &v.fields);
                fields.map(|(name, _)| *name).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The slots that a body looks at, or a task that it starts.
    fn reads(&self, body: usize) -> BTreeSet<u16> {
        let mut slots = BTreeSet::new();
        let owners = &self.owners[usize::from(self.is_second(body))];
        for (op, _) in (self.chunk.ops.iter().zip(owners)).filter(|(_, b)| **b == Some(body)) {
            match op {
                Op::LoadLocal(slot) | Op::Move(_, slot) => _ = slots.insert(*slot),
                Op::LoopStep { counter, limit, .. } => slots.extend([*counter, *limit]),
                Op::Spawn(f) => {
                    for drops in [false, true] {
                        slots.extend(self.reads(self.version(usize::from(*f), drops)));
                    }
                }
                _ => {}
            }
        }
        slots
    }
}

/// Where the code of each function is, if nothing else is in it.
fn codes(chunk: &Chunk) -> Vec<Option<std::ops::Range<usize>>> {
    let count = chunk.functions.len();
    let Some(Op::Jump(top)) = chunk.ops.first() else {
        return vec![None; count];
    };
    let entries = chunk.functions.iter().map(|f| f.entry as usize);
    let mut starts: Vec<usize> = entries.chain([*top as usize]).collect();
    starts.sort_unstable();
    let code = |f: &crate::bytecode::FunctionChunk| {
        let start = f.entry as usize;
        let next = starts.partition_point(|at| *at <= start);
        let code = start..*starts.get(next)?;
        let stays = |op: &Op| {
            let target = op.clone().jump_target_mut().map(|to| *to as usize);
            target.is_none_or(|to| code.contains(&to))
        };
        (chunk.ops[code.clone()].iter().all(stays) && 2 * count < usize::from(u16::MAX))
            .then_some(code)
    };
    chunk.functions.iter().map(code).collect()
}

#[derive(Clone, Copy)]
enum Place {
    Slot(usize, usize),
    Result(usize),
}

/// Host functions whose result holds none of their arguments.
fn only_looks(name: &str) -> bool {
    name.starts_with("sys_to_")
        || matches!(
            name,
            "sys_arr_len"
                | "sys_map_has"
                | "sys_json_encode"
                | "__len"
                | "len"
                | "__is_a"
                | "__bare"
                | "__of_type"
                | "__is_err"
                | "__err_text"
                | "__kind"
                | "__abs"
                | "abs"
                | "display"
                | "to_str"
                | "debug"
                | "hash"
                | "eq"
                | "cmp"
                | "round"
                | "sum"
        )
}
