//! Which code handles values that have to be dropped.
//!
//! A value whose type declares `Drop` carries a guard, and whoever lets go of the last copy runs
//! `drop`. That moment is part of what a program does, so variables which may hold such a value
//! are released where their block ends ([`Op::Release`]), not whenever they are last read. This
//! pass finds those variables: it follows every such value from the literal that makes it
//! through locals, calls, fields, globals, closures, channels and lists.
//!
//! It works on the whole program at once. A variable, a field name or a global counts as holding
//! such a value when any code stores one there. All other code stays exactly as it was.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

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
    /// The functions, and the code outside of them at the end.
    bodies: Vec<Body>,
    /// The body that each op was found in.
    owners: Vec<Option<usize>>,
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
    /// Literals and lists that hold such a value or are one.
    literals: BTreeSet<usize>,
    /// The host may call any function.
    open: bool,
    changed: bool,
}

/// What the pass writes into the chunk.
pub(crate) struct Marks {
    drops: Drops,
    functions: Vec<(bool, Option<Vec<u16>>)>,
    /// `Release` ops to take out.
    idle: Vec<usize>,
}

impl Marks {
    /// `None` when no code that can run makes a value with a `drop` method.
    pub fn of(
        chunk: &Chunk,
        names: &Interner,
        typed: &TypedModule,
        entries: Entries,
    ) -> Option<Self> {
        let declares = |traits: &Vec<SymId>| traits.iter().any(|t| names.resolve(*t) == "Drop");
        let method = |(f, at): (&crate::bytecode::FunctionChunk, u16)| {
            let owner = f.owner.filter(|_| names.resolve(f.name) == "drop")?;
            let declared = typed.impls.get(&owner).is_some_and(declares);
            declared.then_some((owner, at))
        };
        let methods: HashMap<_, _> = chunk.functions.iter().zip(0..).filter_map(method).collect();
        if methods.is_empty() {
            return None;
        }
        let mut bodies: Vec<Body> = Vec::new();
        for f in &chunk.functions {
            bodies.push(Body {
                entries: vec![f.entry as usize],
                reached: entries == Entries::Any,
                ..Body::default()
            });
        }
        bodies.push(Body {
            entries: [0]
                .into_iter()
                .chain(chunk.tests.iter().map(|t| t.entry as usize))
                .collect(),
            reached: true,
            ..Body::default()
        });
        let mut taint = Taint {
            chunk,
            names,
            typed,
            bodies,
            owners: vec![None; chunk.ops.len()],
            methods,
            globals: HashSet::new(),
            any_global: false,
            fields: HashSet::new(),
            any_field: false,
            channels: false,
            cells: false,
            values: BTreeSet::new(),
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
        for (f, (drops, captures)) in chunk.functions.iter_mut().zip(self.functions) {
            f.drops = drops;
            f.captures = captures;
        }
        chunk.drops = self.drops;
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

    fn reach(&mut self, function: usize) {
        let body = &mut self.bodies[function];
        Self::flag(&mut self.changed, &mut body.reached, true);
    }

    fn slot(&self, body: usize, slot: u16) -> Fact {
        let known = self.bodies[body].slots.get(usize::from(slot)).copied();
        known.unwrap_or_default()
    }

    /// `function` gets `args` as its parameters from `first` on.
    fn enter(&mut self, function: usize, first: usize, args: &[Fact]) {
        self.reach(function);
        for (at, arg) in args.iter().enumerate() {
            let tag = self.chunk.functions[function].param_tags.get(first + at);
            let arg = match tag {
                Some(CTag::I64 | CTag::F64 | CTag::Bool) => Fact::NUMBER,
                Some(CTag::Str) => Fact::TEXT,
                _ => *arg,
            };
            self.note(Place::Slot(function, first + at), arg);
        }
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
            self.owners[at] = Some(body);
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
                let f = usize::from(*f);
                self.enter(f, 0, &args);
                self.bodies[f].result
            }
            Op::CallMut(f, _, id) => {
                let f = usize::from(*f);
                self.enter(f, 0, &args);
                let pairs = self.chunk.mut_writebacks.get(usize::from(*id));
                for (slot, param) in pairs.into_iter().flatten() {
                    let value = self.slot(f, *param);
                    self.note(Place::Slot(body, usize::from(*slot)), value);
                }
                self.bodies[f].result
            }
            Op::MakeFn(f) => {
                self.reach(usize::from(*f));
                self.changed |= self.values.insert(usize::from(*f));
                Fact::any(false)
            }
            Op::MakeClosure(f, _) => {
                self.enter(usize::from(*f), 0, &args);
                self.changed |= self.values.insert(usize::from(*f));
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
                    result = result.join(self.bodies[f].result);
                }
                Fact::any(result.drops)
            }
            Op::Spawn(f) => {
                let f = usize::from(*f);
                self.reach(f);
                for (slot, value) in self.bodies[body].slots.clone().into_iter().enumerate() {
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
        let drops = Drops {
            kinds: kinds.collect(),
            globals: globals.collect::<BTreeSet<_>>().into_iter().collect(),
            top_level: self.bodies.last().is_some_and(|b| b.drops),
        };
        let mut idle = Vec::new();
        for (at, op) in self.chunk.ops.iter().enumerate() {
            if let Op::Release(slot) = op
                && !self.owners[at].is_some_and(|body| self.slot(body, *slot).drops)
            {
                idle.push(at);
            }
        }
        let functions = self.chunk.functions.iter().enumerate().map(|(at, f)| {
            let body = &self.bodies[at];
            let slots = || body.slots.iter().chain([&body.result]).any(|f| f.drops);
            let captures = f.captures.as_ref().map(|captures| {
                let reads = self.reads(at);
                captures
                    .iter()
                    .copied()
                    .filter(|slot| reads.contains(slot))
                    .collect()
            });
            (body.drops || slots(), captures)
        });
        Some(Marks {
            drops,
            functions: functions.collect(),
            idle,
        })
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
        for (op, _) in (self.chunk.ops.iter().zip(&self.owners)).filter(|(_, b)| **b == Some(body))
        {
            match op {
                Op::LoadLocal(slot) | Op::Move(_, slot) => _ = slots.insert(*slot),
                Op::LoopStep { counter, limit, .. } => slots.extend([*counter, *limit]),
                Op::Spawn(f) => slots.extend(self.reads(usize::from(*f))),
                _ => {}
            }
        }
        slots
    }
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
