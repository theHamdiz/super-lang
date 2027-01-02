//! From bytecode to typed instructions.
//!
//! Bytecode says `Add`; native code has to know whether that is one integer instruction, one
//! float instruction or something it leaves to the VM. This pass runs a function in the
//! abstract, with kinds in place of values: it starts from the kinds that the arguments really
//! have, and follows every path. Where an op is not one that native code knows, or where two
//! paths disagree about a local that is still needed, it puts an exit: there the VM takes over,
//! in the same state it would have reached itself.
//!
//! A call compiles its callee for the kinds of the arguments. What a recursive function returns
//! is known once one of its paths returns without calling itself; paths that need to know wait
//! for that.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use super::exec::{ARRAY_WORDS, MAX_FRAME};
use crate::bytecode::{Chunk, ELSEWHERE, Op};
use crate::host::{HostEnv, MathFn};
use crate::moves;
use crate::places::Root;
use crate::value::Value;
use super_core::{Held, Interner, SymId};

/// The kinds of values that native code works with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Null,
    Bool,
    Int,
    Float,
    /// [`Value::ArrayI64`]
    Ints,
    /// [`Value::ArrayF64`]
    Floats,
    /// [`Value::ArrayF64`] that began as a list: an integer cannot go in.
    FloatList,
}

impl Kind {
    pub fn of(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Null => Self::Null,
            Value::Bool(_) => Self::Bool,
            Value::Int(_) => Self::Int,
            Value::Float(_) => Self::Float,
            Value::ArrayI64(_) => Self::Ints,
            Value::ArrayF64(a) if a.list => Self::FloatList,
            Value::ArrayF64(_) => Self::Floats,
            _ => return None,
        })
    }

    /// The scalar of this kind that `bits` stand for.
    pub fn value(self, bits: u64) -> Value {
        match self {
            Self::Bool => Value::Bool(bits != 0),
            Self::Int => Value::Int(bits as i64),
            Self::Float => Value::Float(f64::from_bits(bits)),
            _ => Value::Null,
        }
    }

    pub fn is_array(self) -> bool {
        matches!(self, Self::Ints | Self::Floats | Self::FloatList)
    }

    pub fn has_floats(self) -> bool {
        matches!(self, Self::Floats | Self::FloatList)
    }

    /// Numbers and what counts as one in arithmetic.
    fn is_number(self) -> bool {
        matches!(self, Self::Bool | Self::Int | Self::Float)
    }

    pub fn element(self) -> Self {
        if self.has_floats() {
            Self::Float
        } else {
            Self::Int
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Null => "none",
            Self::Bool => "bool",
            Self::Int => "i64",
            Self::Float => "f64",
            Self::Ints => "[i64]",
            Self::Floats => "[f64]",
            Self::FloatList => "[f64] list",
        }
    }
}

/// What is known about a local.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    /// Nobody reads it before it is written again.
    Dead,
    /// Another kind of value. It stays with the VM.
    Opaque,
    Is(Kind),
}

/// The kinds of some parameters, for a listing.
pub fn names(params: &[Slot]) -> String {
    let names = params.iter().map(|slot| match slot {
        Slot::Is(kind) => kind.name(),
        _ => "_",
    });
    names.collect::<Vec<_>>().join(", ")
}

/// A running `for` loop. Its state lives in [`ITER_SLOTS`] extra locals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Iter {
    /// The next number, the end, the start.
    Range,
    /// The next position, the array.
    Over(Kind),
}

pub const ITER_SLOTS: usize = 3;

/// The machine state between two ops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// The locals, then the slots of the iterators.
    pub locals: Vec<Slot>,
    pub stack: Vec<Kind>,
    pub iters: Vec<Iter>,
}

/// What native code was compiled for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub pc: u32,
    /// Whether there is a call to return from. Not so in tests and at module level.
    pub framed: bool,
    pub locals: Vec<Slot>,
    pub iters: Vec<Iter>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntOp {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    UShr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// One step of a stack machine whose operands have known kinds. Depths count from the top of
/// the stack.
#[derive(Clone, Copy, Debug)]
pub enum Inst {
    /// The op at this position begins. An exit goes back to here.
    At(u32),
    Const(Kind, u64),
    Load(u16),
    /// `Load` that leaves nothing behind.
    Take(u16),
    Store(u16),
    Pop,
    Dup,
    /// Convert the integer at this depth.
    ToFloat(usize),
    /// Convert the float at this depth.
    ToInt(usize),
    /// The bool at this depth counts as 0 or 1.
    AsInt(usize),
    /// Whether the scalar at this depth counts as true.
    Truth(usize),
    Int(IntOp),
    IntImm(IntOp, i64),
    /// Exits when the divisor is zero.
    Divide {
        rem: bool,
    },
    IntNeg,
    IntNot,
    IntAbs,
    /// One less, but not below zero.
    Predecessor,
    BoolNot,
    Float(FloatOp),
    FloatRem,
    FloatNeg,
    FloatAbs,
    FloatSqrt,
    Round,
    MathOne(fn(f64) -> f64),
    MathTwo(fn(f64, f64) -> f64),
    IntCmp(Cond),
    FloatCmp(Cond),
    /// `array[index]`. Exits when it is out of bounds.
    Element,
    /// `array[index] = value`, leaving the array. Exits likewise.
    SetElement,
    /// `slots[array][slots[index]]`
    ElementOf {
        array: u16,
        index: u16,
    },
    Length,
    LengthOf(u16),
    Append,
    /// `n` times a value. Exits when there is no such array.
    NewArray,
    /// Exits unless both operands are the same.
    AssertEq,
    IterOpen(Iter),
    IterClose,
    /// Pop a bool and go to `to` if it is `when`; `close` ends the innermost loop on the way.
    Branch {
        to: u32,
        when: bool,
        close: bool,
    },
    Jump(u32),
    Call {
        callee: Callee,
        args: u8,
        /// Index into `chunk.mut_writebacks`.
        back: Option<u16>,
    },
    Return,
    /// The VM goes on from here.
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callee {
    /// Position in [`Unit::versions`].
    Here(usize),
    /// Compiled before.
    Done(usize),
}

/// What a function leaves behind when it returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ret {
    pub kind: Kind,
    /// The parameters that callers with `@` arguments copy back.
    pub params: Vec<(u16, Kind)>,
}

/// A stretch of code with one way in.
#[derive(Clone, Debug)]
pub struct Block {
    pub state: State,
    pub code: Vec<Inst>,
}

/// What stays the same however a body of bytecode is compiled.
#[derive(Debug)]
pub struct Body {
    pub range: Range<usize>,
    pub function: Option<u16>,
    /// Number of locals.
    pub locals: usize,
    pub arity: usize,
    returned: Vec<u16>,
    words: usize,
    /// For each op, and past the last one, the locals that may be read from there on.
    live: Vec<u64>,
    /// Jumped to from elsewhere.
    targets: Vec<bool>,
    /// How many loops each op is in.
    pub depth: Vec<u8>,
}

/// Longest body that is considered at all.
const MAX_BODY: usize = 6000;

impl Body {
    fn new(chunk: &Chunk, facts: &Facts, pc: u32) -> Option<Self> {
        let next = facts
            .starts
            .partition_point(|(start, _)| *start <= pc as usize);
        let (start, function) = *facts.starts.get(next.checked_sub(1)?)?;
        let end = facts.starts.get(next).map_or(chunk.ops.len(), |(s, _)| *s);
        let range = start..end;
        if range.len() > MAX_BODY {
            return None;
        }
        let f = function.map(|f| &chunk.functions[f]);
        let returned = function.map_or(Vec::new(), |f| facts.returned[f].clone());
        let named = moves::highest_slot(chunk, range.clone(), &returned);
        let locals = f
            .map_or(0, |f| usize::from(f.local_count).max(f.arity.into()))
            .max(named.map_or(0, |s| usize::from(s) + 1));
        let words = locals / 64 + 1;
        let mut live = vec![u64::MAX; (range.len() + 1) * words];
        moves::flow(
            chunk,
            range.clone(),
            &returned,
            words,
            |at, _, _, before| {
                let at = (at - start) * words;
                live[at..at + words].copy_from_slice(before);
            },
        );
        let mut targets = vec![false; range.len()];
        let mut edges = vec![0i32; range.len() + 1];
        let mut headers = BTreeMap::new();
        for (at, op) in chunk.ops[range.clone()].iter().enumerate() {
            let Some(target) = op.jump_target().map(|t| t as usize) else {
                continue;
            };
            if !range.contains(&target) {
                continue;
            }
            targets[target - start] = true;
            if target - start <= at {
                headers.insert(target - start, at);
            }
        }
        for (header, last) in headers {
            edges[header] += 1;
            edges[last + 1] -= 1;
        }
        let mut within = 0;
        let depth = edges[..range.len()]
            .iter()
            .map(|change| {
                within += change;
                within.clamp(0, 5) as u8
            })
            .collect();
        Some(Self {
            function: function.map(|f| f as u16),
            locals,
            arity: f.map_or(0, |f| f.arity.into()),
            returned,
            words,
            live,
            targets,
            depth,
            range,
        })
    }

    /// Whether anyone may read `slot` from `pc` on.
    pub fn is_live(&self, pc: u32, slot: usize) -> bool {
        let at = (pc as usize - self.range.start) * self.words;
        slot < self.locals && moves::has(&self.live[at..at + self.words], slot as u16)
    }

    /// What to compile for a call with arguments of these kinds.
    pub fn key_for_call(&self, entry: u32, args: &[Slot]) -> Key {
        let locals = (0..self.locals).map(|slot| match args.get(slot) {
            Some(arg) => *arg,
            None if self.is_live(entry, slot) => Slot::Is(Kind::Null),
            None => Slot::Dead,
        });
        Key {
            pc: entry,
            framed: true,
            locals: locals.collect(),
            iters: Vec::new(),
        }
    }

    fn is_target(&self, pc: u32) -> bool {
        self.targets
            .get((pc as usize).wrapping_sub(self.range.start))
            .copied()
            .unwrap_or(true)
    }

    /// Whether `pc` is where the function begins.
    pub fn is_entry(&self, pc: u32) -> bool {
        self.function.is_some() && pc as usize == self.range.start
    }
}

/// What is true of a whole program. Found when the first piece of it gets hot.
#[derive(Debug)]
pub struct Facts {
    starts: Vec<(usize, Option<usize>)>,
    returned: Vec<Vec<u16>>,
    /// Module-level code, which runs once.
    module_level: Vec<bool>,
    /// Globals that something other than module-level code writes.
    changing: BTreeSet<SymId>,
}

impl Facts {
    pub fn new(chunk: &Chunk) -> Self {
        let mut module_level = vec![false; chunk.ops.len()];
        let mut todo = vec![0];
        while let Some(at) = todo.pop() {
            if at >= chunk.ops.len() || module_level[at] {
                continue;
            }
            module_level[at] = true;
            let op = &chunk.ops[at];
            todo.extend(op.jump_target().map(|t| t as usize));
            if !matches!(op, Op::Jump(_) | Op::Halt) {
                todo.push(at + 1);
            }
        }
        let place = |at: &u32| match chunk.places.get(*at as usize).map(|p| p.root) {
            Some(Root::Global(global)) => Some(global),
            _ => None,
        };
        let changing = chunk
            .ops
            .iter()
            .zip(&module_level)
            .filter(|(_, module_level)| !**module_level)
            .filter_map(|(op, _)| match op {
                Op::StoreGlobal(g) | Op::TakeGlobal(g) | Op::TakeGlobalField(g, _) => Some(*g),
                Op::PlaceTake(at) | Op::PlaceSet(at, _) | Op::PlaceSetIt(at) => place(at),
                _ => None,
            })
            .collect();
        Self {
            starts: moves::body_starts(chunk),
            returned: moves::returned_params(chunk, chunk.is_live()),
            module_level,
            changing,
        }
    }
}

/// A function that was compiled before, as a caller sees it.
#[derive(Clone, Debug)]
pub struct Known {
    pub id: usize,
    pub ret: Ret,
}

/// Everything the pass may look at.
pub struct World<'a> {
    pub chunk: &'a Chunk,
    pub interner: &'a Interner,
    pub host: Option<&'a HostEnv>,
    pub globals: &'a HashMap<SymId, Value>,
    pub facts: &'a Facts,
}

/// Results of earlier compilations. `None` inside: not worth it.
pub trait Earlier {
    fn body(&mut self, world: &World<'_>, pc: u32) -> Option<Arc<Body>>;
    fn version(&self, key: &Key) -> Option<Option<Known>>;
}

/// Bodies by where they start.
#[derive(Default, Debug)]
pub struct Bodies(HashMap<usize, Option<Arc<Body>>>);

impl Bodies {
    pub fn get(&mut self, chunk: &Chunk, facts: &Facts, pc: u32) -> Option<Arc<Body>> {
        let next = facts
            .starts
            .partition_point(|(start, _)| *start <= pc as usize);
        let (start, _) = *facts.starts.get(next.checked_sub(1)?)?;
        self.0
            .entry(start)
            .or_insert_with(|| Body::new(chunk, facts, pc).map(Arc::new))
            .clone()
    }
}

/// A function, or a loop and what follows it, for one set of kinds.
#[derive(Clone, Debug)]
pub struct Version {
    pub key: Key,
    pub body: Arc<Body>,
    pub blocks: BTreeMap<u32, Block>,
    pub ret: Option<Ret>,
    /// Whether some path goes back to where it was.
    pub has_loop: bool,
    /// Position of a `Return` that is reached.
    pub ret_pc: u32,
    /// What each local and each stack position holds at one time or another.
    pub held_locals: Vec<Holds>,
    pub held_stack: Vec<Holds>,
    /// Values of globals that are built into the code.
    pub constants: Vec<(SymId, Value)>,
    /// Ops that are left to the VM.
    pub exits: BTreeSet<u32>,
    /// It never returns.
    hopeless: bool,
}

/// Versions that are compiled together, because they call each other. The first is the one
/// that was asked for.
pub struct Unit {
    pub versions: Vec<Version>,
}

const MAX_VERSIONS: usize = 48;

struct Pass<'a, 'w, E> {
    world: &'a World<'w>,
    earlier: &'a mut E,
    versions: Vec<Version>,
    by_key: HashMap<Key, usize>,
    todo: BTreeSet<(usize, std::cmp::Reverse<u32>)>,
    /// Blocks that need to know what a version returns.
    waiting: Vec<(usize, u32, usize)>,
}

/// Type `key` and what it calls. `None` when native code would not get anywhere.
pub fn analyze<E: Earlier>(world: &World<'_>, earlier: &mut E, key: Key) -> Option<Unit> {
    let pass = walk(world, earlier, key)?;
    let root = &pass.versions[0];
    if !root.has_loop && root.ret.is_none() {
        return None;
    }
    let versions = pass.reachable();
    let fit = versions.iter().all(|v| v.frame_words() <= MAX_FRAME);
    fit.then_some(Unit { versions })
}

/// The first op of `key` that is left to the VM.
pub fn first_exit<E: Earlier>(world: &World<'_>, earlier: &mut E, key: Key) -> Option<u32> {
    let pass = walk(world, earlier, key)?;
    pass.versions[0].exits.first().copied()
}

fn walk<'a, 'w, E: Earlier>(
    world: &'a World<'w>,
    earlier: &'a mut E,
    key: Key,
) -> Option<Pass<'a, 'w, E>> {
    let mut pass = Pass {
        world,
        earlier,
        versions: Vec::new(),
        by_key: HashMap::new(),
        todo: BTreeSet::new(),
        waiting: Vec::new(),
    };
    pass.version(key)?;
    loop {
        // The newest version first, so that callers find out what it returns.
        while let Some((version, pc)) = pass.todo.pop_last() {
            pass.block(version, pc.0);
        }
        if pass.waiting.is_empty() {
            break;
        }
        // Whoever is still waited for does not return on any path that is known here.
        for version in &mut pass.versions {
            version.hopeless |= version.ret.is_none();
        }
        for (version, pc, _) in std::mem::take(&mut pass.waiting) {
            pass.todo.insert((version, std::cmp::Reverse(pc)));
        }
    }
    Some(pass)
}

impl<E: Earlier> Pass<'_, '_, E> {
    fn version(&mut self, key: Key) -> Option<usize> {
        if let Some(known) = self.by_key.get(&key) {
            return Some(*known);
        }
        if self.versions.len() == MAX_VERSIONS {
            return None;
        }
        let body = self.earlier.body(self.world, key.pc)?;
        let mut locals = key.locals.clone();
        // The slots of the loops around are filled in like the others.
        for iter in &key.iters {
            locals.extend(match iter {
                Iter::Range => [Slot::Is(Kind::Int); ITER_SLOTS],
                Iter::Over(array) => [Slot::Is(Kind::Int), Slot::Is(*array), Slot::Dead],
            });
        }
        let state = State {
            locals,
            stack: Vec::new(),
            iters: key.iters.clone(),
        };
        let pc = key.pc;
        let mut version = Version {
            key: key.clone(),
            body,
            blocks: BTreeMap::new(),
            ret: None,
            has_loop: false,
            ret_pc: 0,
            held_locals: Vec::new(),
            held_stack: Vec::new(),
            constants: Vec::new(),
            exits: BTreeSet::new(),
            hopeless: false,
        };
        version.note_locals(&state);
        if version.frame_words() > MAX_FRAME {
            return None;
        }
        version.blocks.insert(
            pc,
            Block {
                state,
                code: Vec::new(),
            },
        );
        let id = self.versions.len();
        self.versions.push(version);
        self.by_key.insert(key, id);
        self.todo.insert((id, std::cmp::Reverse(pc)));
        Some(id)
    }

    /// Only the versions that code can get to, with calls renumbered.
    fn reachable(mut self) -> Vec<Version> {
        let mut order = vec![0];
        let mut place = vec![None; self.versions.len()];
        place[0] = Some(0);
        let mut next = 0;
        while let Some(&id) = order.get(next) {
            next += 1;
            for block in self.versions[id].blocks.values_mut() {
                for inst in &mut block.code {
                    if let Inst::Call {
                        callee: Callee::Here(callee),
                        ..
                    } = inst
                    {
                        let at = *place[*callee].get_or_insert_with(|| {
                            order.push(*callee);
                            order.len() - 1
                        });
                        *callee = at;
                    }
                }
            }
        }
        let mut versions: Vec<_> = self.versions.into_iter().map(Some).collect();
        order
            .into_iter()
            .filter_map(|id| versions[id].take())
            .collect()
    }

    fn block(&mut self, version: usize, pc: u32) {
        let v = &self.versions[version];
        let body = Arc::clone(&v.body);
        let Some(block) = v.blocks.get(&pc) else {
            return;
        };
        let mut typer = Typer {
            world: self.world,
            body: &body,
            framed: v.key.framed,
            state: block.state.clone(),
            code: Vec::new(),
            pc,
            edges: Vec::new(),
            constants: Vec::new(),
            exits: Vec::new(),
            stacked: Vec::new(),
            locals: Vec::new(),
            has_loop: false,
        };
        let mut returned = None;
        loop {
            let at = typer.pc;
            if at != pc && body.is_target(at) {
                typer.code.push(Inst::Jump(at));
                typer.edge(at);
                break;
            }
            let op = match self.world.chunk.ops.get(at as usize) {
                Some(op) if body.range.contains(&(at as usize)) => op,
                _ => {
                    typer.exit();
                    break;
                }
            };
            typer.code.push(Inst::At(at));
            typer.pc += 1;
            let next = match op {
                Op::Call(f, args) => self.call(&mut typer, *f, *args, None),
                Op::CallMut(f, args, back) => self.call(&mut typer, *f, *args, Some(*back)),
                Op::Return => {
                    returned = typer.ret(&self.versions[version]);
                    if returned.is_some() {
                        Next::Stop
                    } else {
                        Next::Exit
                    }
                }
                op => typer.op(op),
            };
            match next {
                Next::On => {}
                Next::Stop => break,
                Next::Exit => {
                    typer.pc = at;
                    typer.exit();
                    break;
                }
                Next::Wait(on) => {
                    self.waiting.push((version, pc, on));
                    return;
                }
            }
        }
        let Typer {
            code,
            edges,
            constants,
            exits,
            stacked,
            locals,
            has_loop,
            ..
        } = typer;
        let v = &mut self.versions[version];
        for (at, kind) in stacked {
            note(&mut v.held_stack, at, kind);
        }
        for (at, kind) in locals {
            note(&mut v.held_locals, at, kind);
        }
        v.has_loop |= has_loop;
        v.exits.extend(exits);
        for constant in constants {
            if !v.constants.iter().any(|(g, _)| *g == constant.0) {
                v.constants.push(constant);
            }
        }
        if let Some(block) = v.blocks.get_mut(&pc) {
            block.code = code;
        }
        if let Some(ret) = returned
            && v.ret.is_none()
        {
            v.ret = Some(ret);
            v.ret_pc = typer_ret_pc(&v.blocks[&pc].code);
            self.waiting.retain(|(waiting, at, on)| {
                let ready = *on == version;
                if ready {
                    self.todo.insert((*waiting, std::cmp::Reverse(*at)));
                }
                !ready
            });
        }
        for (target, state) in edges {
            let v = &mut self.versions[version];
            if v.blocks.contains_key(&target) {
                continue;
            }
            v.blocks.insert(
                target,
                Block {
                    state,
                    code: Vec::new(),
                },
            );
            self.todo.insert((version, std::cmp::Reverse(target)));
        }
    }

    fn call(&mut self, typer: &mut Typer<'_, '_>, f: u16, args: u8, back: Option<u16>) -> Next {
        let count = usize::from(args);
        let Some(function) = self.world.chunk.functions.get(usize::from(f)) else {
            return Next::Exit;
        };
        if function.entry == ELSEWHERE || function.arity != args || typer.state.stack.len() < count
        {
            return Next::Exit;
        }
        let Some(body) = self.earlier.body(self.world, function.entry) else {
            return Next::Exit;
        };
        if !body.is_entry(function.entry) {
            return Next::Exit;
        }
        let pairs = back.and_then(|id| self.world.chunk.mut_writebacks.get(usize::from(id)));
        let pairs = pairs.map_or(&[][..], Vec::as_slice);
        // Each parameter moves back to one place.
        let mut params: Vec<u16> = pairs.iter().map(|(_, param)| *param).collect();
        params.sort_unstable();
        params.dedup();
        if params.len() != pairs.len() {
            return Next::Exit;
        }
        let first = typer.state.stack.len() - count;
        let args: Vec<_> = typer.state.stack[first..]
            .iter()
            .copied()
            .map(Slot::Is)
            .collect();
        let key = body.key_for_call(function.entry, &args);
        let (callee, ret) = match self.earlier.version(&key) {
            Some(None) => return Next::Exit,
            Some(Some(known)) => (Callee::Done(known.id), known.ret),
            None => {
                let Some(id) = self.version(key) else {
                    return Next::Exit;
                };
                match &self.versions[id] {
                    Version { hopeless: true, .. } => return Next::Exit,
                    Version { ret: Some(ret), .. } => (Callee::Here(id), ret.clone()),
                    _ => return Next::Wait(id),
                }
            }
        };
        typer.state.stack.truncate(first);
        typer.code.push(Inst::Call {
            callee,
            args: count as u8,
            back,
        });
        for (slot, param) in pairs {
            let Some((_, kind)) = ret.params.iter().find(|(p, _)| p == param) else {
                // Every version returns all of them.
                debug_assert!(false, "parameter {param} is not returned");
                return Next::Exit;
            };
            typer.set_local(usize::from(*slot), Slot::Is(*kind));
        }
        typer.push(ret.kind);
        Next::On
    }
}

fn typer_ret_pc(code: &[Inst]) -> u32 {
    let at = |inst: &Inst| match inst {
        Inst::At(pc) => Some(*pc),
        _ => None,
    };
    code.iter().rev().find_map(at).unwrap_or(0)
}

/// The kinds of values that one place holds in the course of a function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    pub int: bool,
    pub float: bool,
    pub array: bool,
}

impl Holds {
    /// Size of the place in a frame.
    pub fn words(self) -> usize {
        if self.array { ARRAY_WORDS } else { 1 }
    }
}

fn note(held: &mut Vec<Holds>, at: usize, kind: Kind) {
    if held.len() <= at {
        held.resize(at + 1, Holds::default());
    }
    match kind {
        Kind::Null => {}
        Kind::Bool | Kind::Int => held[at].int = true,
        Kind::Float => held[at].float = true,
        Kind::Ints | Kind::Floats | Kind::FloatList => held[at].array = true,
    }
}

impl Version {
    fn note_locals(&mut self, state: &State) {
        for (at, slot) in state.locals.iter().enumerate() {
            let kind = match slot {
                Slot::Is(kind) => *kind,
                _ => Kind::Null,
            };
            note(&mut self.held_locals, at, kind);
        }
    }

    /// Every call in the code.
    pub fn calls(&self) -> impl Iterator<Item = Callee> {
        let code = self.blocks.values().flat_map(|block| &block.code);
        code.filter_map(|inst| match inst {
            Inst::Call { callee, .. } => Some(*callee),
            _ => None,
        })
    }

    /// Whether every instruction runs at most once.
    pub fn is_straight(&self) -> bool {
        !self.has_loop && self.calls().next().is_none()
    }

    /// Number of instructions.
    pub fn len(&self) -> usize {
        let code = self.blocks.values().flat_map(|block| &block.code);
        code.filter(|inst| !matches!(inst, Inst::At(_))).count()
    }

    /// The functions among them that were compiled before.
    pub fn callees(&self) -> impl Iterator<Item = usize> {
        self.calls().filter_map(|callee| match callee {
            Callee::Done(id) => Some(id),
            Callee::Here(_) => None,
        })
    }

    /// The function and the kinds of its parameters.
    pub fn name(&self, world: &World<'_>) -> String {
        let name = self.body.function.map_or("", |f| {
            let function = &world.chunk.functions[usize::from(f)];
            world.interner.resolve(function.name)
        });
        let params = &self.key.locals[..self.body.arity];
        format!("{}({})", super_core::names::plain(name), names(params))
    }

    /// Size of the frame.
    pub fn frame_words(&self) -> usize {
        let places = self.held_locals.iter().chain(&self.held_stack);
        places.map(|held| held.words()).sum()
    }
}

/// How the walk through a block goes on.
enum Next {
    On,
    Stop,
    /// The op is for the VM.
    Exit,
    /// It has to be known what this version returns.
    Wait(usize),
}

/// Walks through one block.
struct Typer<'a, 'w> {
    world: &'a World<'w>,
    body: &'a Body,
    framed: bool,
    state: State,
    code: Vec<Inst>,
    pc: u32,
    edges: Vec<(u32, State)>,
    constants: Vec<(SymId, Value)>,
    exits: Vec<u32>,
    stacked: Vec<(usize, Kind)>,
    locals: Vec<(usize, Kind)>,
    has_loop: bool,
}

impl Typer<'_, '_> {
    fn exit(&mut self) {
        self.code.push(Inst::Exit);
        self.exits.push(self.pc);
    }

    fn push(&mut self, kind: Kind) {
        self.stacked.push((self.state.stack.len(), kind));
        self.state.stack.push(kind);
    }

    /// Kinds of the two topmost values.
    fn pair(&self) -> Option<(Kind, Kind)> {
        match self.state.stack.as_slice() {
            [.., a, b] => Some((*a, *b)),
            _ => None,
        }
    }

    fn top(&self) -> Option<Kind> {
        self.state.stack.last().copied()
    }

    /// Emit `inst`, which takes `pops` values and leaves one of `kind`.
    fn apply(&mut self, inst: Inst, pops: usize, kind: Kind) -> Next {
        self.code.push(inst);
        self.state.stack.truncate(self.state.stack.len() - pops);
        self.push(kind);
        Next::On
    }

    fn constant(&mut self, kind: Kind, bits: u64) -> Next {
        self.apply(Inst::Const(kind, bits), 0, kind)
    }

    /// Replace the top by a constant.
    fn replace(&mut self, kind: Kind, bits: u64) -> Next {
        self.code.push(Inst::Pop);
        self.state.stack.pop();
        self.constant(kind, bits)
    }

    fn set_local(&mut self, slot: usize, to: Slot) {
        if let Slot::Is(kind) = to {
            self.locals.push((slot, kind));
        }
        if self.state.locals.len() <= slot {
            self.state.locals.resize(slot + 1, Slot::Dead);
        }
        self.state.locals[slot] = to;
    }

    fn local(&self, slot: u16) -> Slot {
        let known = self.state.locals.get(usize::from(slot));
        known.copied().unwrap_or(Slot::Dead)
    }

    fn load(&mut self, slot: u16, take: bool) -> Next {
        let Slot::Is(kind) = self.local(slot) else {
            return Next::Exit;
        };
        if kind == Kind::Null {
            return self.constant(kind, 0);
        }
        if take && kind.is_array() {
            self.code.push(Inst::Take(slot));
            self.set_local(slot.into(), Slot::Is(Kind::Null));
        } else {
            self.code.push(Inst::Load(slot));
        }
        self.push(kind);
        Next::On
    }

    fn store(&mut self, slot: u16) -> Next {
        let Some(kind) = self.state.stack.pop() else {
            return Next::Exit;
        };
        let iterators = usize::from(slot) >= self.body.locals;
        if iterators || self.body.is_live(self.pc, slot.into()) {
            self.code.push(Inst::Store(slot));
            self.set_local(slot.into(), Slot::Is(kind));
        } else {
            self.code.push(Inst::Pop);
        }
        Next::On
    }

    /// First slot of the innermost iterator, or of the one that is about to begin.
    fn iter_slot(&self, open: bool) -> u16 {
        let index = self.state.iters.len() - usize::from(open);
        (self.body.locals + index * ITER_SLOTS) as u16
    }

    /// The next op, if control can only come to it from here.
    fn following(&self) -> Option<&Op> {
        let inside = self.body.range.contains(&(self.pc as usize));
        (inside && !self.body.is_target(self.pc)).then(|| &self.world.chunk.ops[self.pc as usize])
    }

    /// Convert the value at `depth` to `i64`, as arithmetic does.
    fn as_int(&mut self, depth: usize) {
        let at = self.state.stack.len() - 1 - depth;
        match self.state.stack[at] {
            Kind::Float => self.code.push(Inst::ToInt(depth)),
            Kind::Bool => self.code.push(Inst::AsInt(depth)),
            _ => {}
        }
        self.state.stack[at] = Kind::Int;
    }

    fn as_float(&mut self, depth: usize) {
        let at = self.state.stack.len() - 1 - depth;
        if self.state.stack[at] != Kind::Float {
            self.code.push(Inst::ToFloat(depth));
        }
        self.state.stack[at] = Kind::Float;
    }

    fn arithmetic(&mut self, int: Inst, float: Inst) -> Next {
        match self.pair() {
            Some((a, b)) if a.is_number() && b.is_number() => {
                if a == Kind::Float || b == Kind::Float {
                    self.as_float(1);
                    self.as_float(0);
                    self.apply(float, 2, Kind::Float)
                } else {
                    self.as_int(1);
                    self.as_int(0);
                    self.apply(int, 2, Kind::Int)
                }
            }
            _ => Next::Exit,
        }
    }

    fn with_immediate(&mut self, int: IntOp, float: FloatOp, imm: i64) -> Next {
        match self.top() {
            Some(Kind::Float) => {
                let _ = self.constant(Kind::Float, (imm as f64).to_bits());
                self.apply(Inst::Float(float), 2, Kind::Float)
            }
            Some(Kind::Int | Kind::Bool) => {
                self.as_int(0);
                self.apply(Inst::IntImm(int, imm), 1, Kind::Int)
            }
            _ => Next::Exit,
        }
    }

    fn bits(&mut self, op: IntOp) -> Next {
        match self.pair() {
            Some((a, b)) if a.is_number() && b.is_number() => {
                self.as_int(1);
                self.as_int(0);
                self.apply(Inst::Int(op), 2, Kind::Int)
            }
            _ => Next::Exit,
        }
    }

    /// `==` and the orderings, as [`crate::traits`] defines them.
    fn compare(&mut self, cond: Cond) -> Next {
        let Some((a, b)) = self.pair() else {
            return Next::Exit;
        };
        let equality = matches!(cond, Cond::Eq | Cond::Ne);
        let scalars = !a.is_array() && !b.is_array();
        let float = a == Kind::Float || b == Kind::Float;
        let comparable = match (a, b) {
            (Kind::Null, _) | (_, Kind::Null) => false,
            // `true == 1` does not hold, while `true < 2` does.
            (Kind::Bool, b) if b != Kind::Bool => !equality,
            (a, Kind::Bool) if a != Kind::Bool => !equality,
            _ => scalars,
        };
        if comparable && float {
            self.as_float(1);
            self.as_float(0);
            self.apply(Inst::FloatCmp(cond), 2, Kind::Bool)
        } else if comparable {
            self.apply(Inst::IntCmp(cond), 2, Kind::Bool)
        } else if equality && scalars {
            let equal = a == b;
            self.code.push(Inst::Pop);
            self.state.stack.pop();
            self.replace(Kind::Bool, u64::from(equal == (cond == Cond::Eq)))
        } else {
            Next::Exit
        }
    }

    /// Turn the value at `depth` into a bool. False if that is for the VM.
    fn truth(&mut self, depth: usize) -> bool {
        let Some(at) = self.state.stack.len().checked_sub(depth + 1) else {
            return false;
        };
        let kind = self.state.stack[at];
        if kind.is_array() {
            return false;
        }
        if kind != Kind::Bool {
            self.code.push(Inst::Truth(depth));
            self.state.stack[at] = Kind::Bool;
        }
        true
    }

    /// Pop a bool and go to `to` if it is `when`.
    fn branch(&mut self, to: u32, when: bool, close: bool) -> Next {
        self.state.stack.pop();
        self.code.push(Inst::Branch { to, when, close });
        let kept = close.then(|| self.state.iters.pop()).flatten();
        self.edge(to);
        self.state.iters.extend(kept);
        Next::On
    }

    /// Control may go from here to `to`.
    fn edge(&mut self, to: u32) {
        if !self.body.range.contains(&(to as usize)) {
            return;
        }
        self.has_loop |= to < self.pc;
        self.edges.push((to, self.entry_state(to)));
    }

    /// The state that a block at `to` begins with when control comes from here: what nobody
    /// reads is forgotten.
    fn entry_state(&self, to: u32) -> State {
        let mut state = self.state.clone();
        let slots = self.body.locals + state.iters.len() * ITER_SLOTS;
        state.locals.truncate(slots);
        for (slot, known) in state.locals.iter_mut().enumerate() {
            if slot < self.body.locals && !self.body.is_live(to, slot) {
                *known = Slot::Dead;
            }
        }
        state
    }

    fn ret(&mut self, version: &Version) -> Option<Ret> {
        if !self.framed {
            return None;
        }
        let ret = Ret {
            kind: self.top()?,
            params: self
                .body
                .returned
                .iter()
                .map(|param| match self.local(*param) {
                    Slot::Is(kind) => Some((*param, kind)),
                    _ => None,
                })
                .collect::<Option<_>>()?,
        };
        if version.ret.as_ref().is_some_and(|known| *known != ret) {
            return None;
        }
        self.code.push(Inst::Return);
        Some(ret)
    }

    fn op(&mut self, op: &Op) -> Next {
        match op {
            // Loops that may run in parallel run in order here, as in the VM.
            Op::Nop | Op::ParEachBegin(_) => Next::On,
            Op::LoadConst(at) => match &self.world.chunk.consts[*at as usize] {
                Value::Null => self.constant(Kind::Null, 0),
                Value::Bool(b) => self.constant(Kind::Bool, u64::from(*b)),
                Value::Int(n) => self.constant(Kind::Int, *n as u64),
                Value::Float(f) => self.constant(Kind::Float, f.to_bits()),
                _ => Next::Exit,
            },
            Op::LoadLocal(slot) => self.load(*slot, false),
            Op::TakeLocal(slot) => self.load(*slot, true),
            Op::StoreLocal(slot) => self.store(*slot),
            // The kinds that native code knows have no `drop` method.
            Op::Release(slot) if matches!(self.local(*slot), Slot::Is(_)) => Next::On,
            Op::Move(to, from) => match self.load(*from, false) {
                Next::On => self.store(*to),
                next => next,
            },
            Op::LoadGlobal(global) => self.global(*global),
            Op::Pop => {
                if self.state.stack.pop().is_none() {
                    return Next::Exit;
                }
                self.code.push(Inst::Pop);
                Next::On
            }
            Op::Dup => self.dup(),
            Op::Add => self.arithmetic(Inst::Int(IntOp::Add), Inst::Float(FloatOp::Add)),
            Op::Sub => self.arithmetic(Inst::Int(IntOp::Sub), Inst::Float(FloatOp::Sub)),
            Op::Mul => self.arithmetic(Inst::Int(IntOp::Mul), Inst::Float(FloatOp::Mul)),
            Op::Div => self.arithmetic(Inst::Divide { rem: false }, Inst::Float(FloatOp::Div)),
            Op::Rem => self.arithmetic(Inst::Divide { rem: true }, Inst::FloatRem),
            Op::AddImm(n) => self.with_immediate(IntOp::Add, FloatOp::Add, *n),
            Op::SubImm(n) => self.with_immediate(IntOp::Sub, FloatOp::Sub, *n),
            Op::MulImm(n) => self.with_immediate(IntOp::Mul, FloatOp::Mul, *n),
            Op::BitAnd => self.bits(IntOp::And),
            Op::BitOr => self.bits(IntOp::Or),
            Op::BitXor => self.bits(IntOp::Xor),
            Op::Shl => self.bits(IntOp::Shl),
            Op::Shr => self.bits(IntOp::Shr),
            Op::UShr => self.bits(IntOp::UShr),
            Op::BitNot | Op::Neg => match self.top() {
                Some(Kind::Float) if matches!(op, Op::Neg) => {
                    self.apply(Inst::FloatNeg, 1, Kind::Float)
                }
                Some(kind) if kind.is_number() => {
                    self.as_int(0);
                    let neg = matches!(op, Op::Neg);
                    self.apply(if neg { Inst::IntNeg } else { Inst::IntNot }, 1, Kind::Int)
                }
                _ => Next::Exit,
            },
            Op::ToFloat => {
                if self.top() == Some(Kind::Int) {
                    self.as_float(0);
                }
                self.unless_empty()
            }
            Op::Hold(held, absent) => match (self.top(), held) {
                (Some(Kind::Int), Held::Float) => {
                    self.as_float(0);
                    Next::On
                }
                (Some(Kind::Int), Held::Int)
                | (Some(Kind::Float), Held::Float)
                | (Some(Kind::Bool), Held::Bool) => Next::On,
                // Rounded or tested by the interpreter.
                (Some(Kind::Null), _) if *absent => Next::On,
                _ => Next::Exit,
            },
            Op::Not => {
                if !self.truth(0) {
                    return Next::Exit;
                }
                self.apply(Inst::BoolNot, 1, Kind::Bool)
            }
            Op::And | Op::OrLog => {
                if self
                    .pair()
                    .is_none_or(|(a, b)| a.is_array() || b.is_array())
                {
                    return Next::Exit;
                }
                self.truth(1);
                self.truth(0);
                let and = matches!(op, Op::And);
                let op = if and { IntOp::And } else { IntOp::Or };
                self.apply(Inst::Int(op), 2, Kind::Bool)
            }
            Op::Eq => self.compare(Cond::Eq),
            Op::Ne => self.compare(Cond::Ne),
            Op::Lt => self.compare(Cond::Lt),
            Op::Le => self.compare(Cond::Le),
            Op::Gt => self.compare(Cond::Gt),
            Op::Ge => self.compare(Cond::Ge),
            Op::Jump(to) => {
                self.code.push(Inst::Jump(*to));
                self.edge(*to);
                Next::Stop
            }
            Op::JumpIfFalse(to) | Op::JumpIfTrue(to) => {
                if !self.truth(0) {
                    return Next::Exit;
                }
                self.branch(*to, matches!(op, Op::JumpIfTrue(_)), false)
            }
            Op::JumpIfLt(to) => self.compare_and_branch(Cond::Lt, *to),
            Op::JumpIfGe(to) => self.compare_and_branch(Cond::Ge, *to),
            Op::JumpIfEq(to) => self.compare_and_branch(Cond::Eq, *to),
            Op::JumpIfNe(to) => self.compare_and_branch(Cond::Ne, *to),
            Op::LoopStep {
                counter,
                limit,
                body,
            } => {
                let int = |slot| matches!(slot, Slot::Is(Kind::Int));
                if !int(self.local(*counter)) || !int(self.local(*limit)) {
                    return Next::Exit;
                }
                let _ = self.load(*counter, false);
                let _ = self.apply(Inst::IntImm(IntOp::Add, 1), 1, Kind::Int);
                self.state.stack.pop();
                self.code.push(Inst::Store(*counter));
                let _ = self.load(*counter, false);
                let _ = self.load(*limit, false);
                let _ = self.apply(Inst::IntCmp(Cond::Lt), 2, Kind::Bool);
                self.branch(*body, true, false)
            }
            Op::IsVariant(tag) => match self.top() {
                Some(Kind::Int) => {
                    let _ = self.constant(Kind::Int, u64::from(*tag));
                    self.apply(Inst::IntCmp(Cond::Eq), 2, Kind::Bool)
                }
                Some(kind) if !kind.is_array() => self.replace(Kind::Bool, 0),
                _ => Next::Exit,
            },
            Op::SumTag => match self.top() {
                Some(Kind::Int) => Next::On,
                Some(kind) if !kind.is_array() => self.replace(Kind::Int, 0),
                _ => Next::Exit,
            },
            Op::IsAbsent => match self.top() {
                Some(kind) => self.constant(Kind::Bool, u64::from(kind == Kind::Null)),
                None => Next::Exit,
            },
            // The kinds of compiled code are numbers, truth values and lists.
            Op::IsFn => match self.top() {
                Some(_) => self.constant(Kind::Bool, 0),
                None => Next::Exit,
            },
            Op::OrElse => self.unless_empty(),
            Op::AssertEq => match self.pair() {
                Some((a, b)) if a == b && a.is_number() => {
                    self.apply(Inst::AssertEq, 2, Kind::Bool)
                }
                _ => Next::Exit,
            },
            Op::IndexGet | Op::LoadSliceUnchecked => match self.pair() {
                Some((array, index)) if array.is_array() && index == Kind::Int => {
                    self.apply(Inst::Element, 2, array.element())
                }
                _ => Next::Exit,
            },
            Op::IndexSet | Op::StoreSliceUnchecked => {
                let [.., array, index, value] = self.state.stack[..] else {
                    return Next::Exit;
                };
                if index != Kind::Int || !self.fits(array, value) {
                    return Next::Exit;
                }
                self.apply(Inst::SetElement, 3, array)
            }
            Op::MakeRange => self.range(),
            Op::IterBegin => {
                let Some(array) = self.top().filter(|k| k.is_array()) else {
                    return Next::Exit;
                };
                let slot = self.iter_slot(false);
                let _ = self.store(slot + 1);
                let _ = self.constant(Kind::Int, 0);
                let _ = self.store(slot);
                self.open(Iter::Over(array))
            }
            Op::IterNext(done) => {
                let Some(iter) = self.state.iters.last().copied() else {
                    return Next::Exit;
                };
                let slot = self.iter_slot(true);
                let _ = self.load(slot, false);
                let _ = match iter {
                    Iter::Range => self.load(slot + 1, false),
                    Iter::Over(_) => self.apply(Inst::LengthOf(slot + 1), 0, Kind::Int),
                };
                let _ = self.apply(Inst::IntCmp(Cond::Ge), 2, Kind::Bool);
                self.branch(*done, true, true)
            }
            Op::PushIt => self.element(),
            Op::PushIndex => self.position(),
            Op::IterPop => {
                if self.state.iters.pop().is_none() {
                    return Next::Exit;
                }
                self.code.push(Inst::IterClose);
                Next::On
            }
            Op::CallHost(name, args) => self.host(*name, usize::from(*args)),
            _ => Next::Exit,
        }
    }

    fn unless_empty(&self) -> Next {
        if self.state.stack.is_empty() {
            Next::Exit
        } else {
            Next::On
        }
    }

    /// Whether `value` can go into `array` without making it another kind of array. An integer
    /// is converted on the way into an array of floats.
    fn fits(&mut self, array: Kind, value: Kind) -> bool {
        match (array, value) {
            (Kind::Ints, Kind::Int) | (Kind::Floats | Kind::FloatList, Kind::Float) => true,
            (Kind::Floats, Kind::Int) => {
                self.as_float(0);
                true
            }
            _ => false,
        }
    }

    fn dup(&mut self) -> Next {
        let Some(kind) = self.top() else {
            return Next::Exit;
        };
        // `Dup; StoreLocal; Pop` is how an assignment that nobody uses the value of ends.
        if let Some(Op::StoreLocal(slot)) = self.following() {
            let slot = *slot;
            self.pc += 1;
            if matches!(self.following(), Some(Op::Pop)) {
                self.pc += 1;
                return self.store(slot);
            }
            self.pc -= 1;
        }
        self.apply(Inst::Dup, 0, kind)
    }

    fn compare_and_branch(&mut self, cond: Cond, to: u32) -> Next {
        match self.compare(cond) {
            Next::On => self.branch(to, true, false),
            next => next,
        }
    }

    /// A global that keeps the value it has now is a constant.
    fn global(&mut self, global: SymId) -> Next {
        let world = self.world;
        let module_level = world.facts.module_level.get(self.pc as usize - 1);
        if module_level != Some(&false) || world.facts.changing.contains(&global) {
            return Next::Exit;
        }
        let Some(value) = world.globals.get(&global) else {
            return Next::Exit;
        };
        let bits = match value {
            Value::Bool(b) => u64::from(*b),
            Value::Int(n) => *n as u64,
            Value::Float(f) => f.to_bits(),
            _ => return Next::Exit,
        };
        self.constants.push((global, value.clone()));
        self.constant(Kind::of(value).unwrap_or(Kind::Null), bits)
    }

    fn open(&mut self, iter: Iter) -> Next {
        self.code.push(Inst::IterOpen(iter));
        self.state.iters.push(iter);
        Next::On
    }

    /// `start..end`, if a loop begins with it.
    fn range(&mut self) -> Next {
        let numbers = self
            .pair()
            .is_some_and(|(a, b)| a.is_number() && b.is_number());
        if !numbers || !matches!(self.following(), Some(Op::IterBegin)) {
            return Next::Exit;
        }
        self.pc += 1;
        self.as_int(1);
        self.as_int(0);
        let slot = self.iter_slot(false);
        let _ = self.store(slot + 1);
        let _ = self.apply(Inst::Dup, 0, Kind::Int);
        let _ = self.store(slot + 2);
        let _ = self.store(slot);
        self.open(Iter::Range)
    }

    /// `it`, after which the loop is at the next element.
    fn element(&mut self) -> Next {
        let Some(iter) = self.state.iters.last().copied() else {
            return Next::Exit;
        };
        let slot = self.iter_slot(true);
        let _ = match iter {
            Iter::Range => self.load(slot, false),
            Iter::Over(array) => self.apply(
                Inst::ElementOf {
                    array: slot + 1,
                    index: slot,
                },
                0,
                array.element(),
            ),
        };
        if let Some(Op::StoreLocal(to)) = self.following() {
            let to = *to;
            self.pc += 1;
            let _ = self.store(to);
        }
        let _ = self.load(slot, false);
        let _ = self.apply(Inst::IntImm(IntOp::Add, 1), 1, Kind::Int);
        self.store(slot)
    }

    /// `index`: how far the loop is.
    fn position(&mut self) -> Next {
        let Some(iter) = self.state.iters.last().copied() else {
            return Next::Exit;
        };
        if let Some(Op::StoreLocal(to)) = self.following()
            && !self.body.is_live(self.pc + 1, usize::from(*to))
        {
            self.pc += 1;
            return Next::On;
        }
        let slot = self.iter_slot(true);
        let _ = self.load(slot, false);
        if iter == Iter::Range {
            let _ = self.load(slot + 2, false);
            let _ = self.apply(Inst::Int(IntOp::Sub), 2, Kind::Int);
        }
        self.apply(Inst::Predecessor, 1, Kind::Int)
    }

    /// The functions that the VM answers itself, in the order it looks for them, and the
    /// mathematical ones of the host.
    fn host(&mut self, name: SymId, args: usize) -> Next {
        let raw = self.world.interner.resolve(name);
        let bare = crate::traits::bare_name(raw);
        let Some(first) = self.state.stack.len().checked_sub(args) else {
            return Next::Exit;
        };
        let kinds = self.state.stack[first..].to_vec();
        match (bare, kinds.as_slice()) {
            ("eq", [_, _]) => self.compare(Cond::Eq),
            ("__len" | "__field_len" | "len" | "sys_arr_len", [array]) if array.is_array() => {
                self.apply(Inst::Length, 1, Kind::Int)
            }
            ("clone", [_]) => Next::On,
            ("__to_int", [Kind::Int]) | ("__to_float", [Kind::Float]) => Next::On,
            ("__to_int", [Kind::Float]) => {
                self.as_int(0);
                Next::On
            }
            // Numbers and lists of numbers hold no value of a named type.
            ("__plain" | "__bare", _) => {
                for _ in 0..args {
                    self.code.push(Inst::Pop);
                    self.state.stack.pop();
                }
                if matches!(self.following(), Some(Op::JumpIfFalse(_))) {
                    self.pc += 1;
                    return Next::On;
                }
                self.constant(Kind::Bool, 1)
            }
            ("__abs" | "abs", [Kind::Float]) => self.apply(Inst::FloatAbs, 1, Kind::Float),
            ("__abs" | "abs", [Kind::Int | Kind::Bool]) => {
                self.as_int(0);
                self.apply(Inst::IntAbs, 1, Kind::Int)
            }
            ("round", [value]) if value.is_number() => {
                self.as_float(0);
                let _ = self.constant(Kind::Int, 0);
                self.apply(Inst::Round, 2, Kind::Float)
            }
            ("round", [value, places]) if value.is_number() && places.is_number() => {
                self.as_float(1);
                self.as_int(0);
                self.apply(Inst::Round, 2, Kind::Float)
            }
            ("sys_arr_new", [len, Kind::Int]) if len.is_number() => {
                self.as_int(1);
                self.apply(Inst::NewArray, 2, Kind::Ints)
            }
            ("sys_arr_new", [len, Kind::Float]) if len.is_number() => {
                self.as_int(1);
                self.apply(Inst::NewArray, 2, Kind::Floats)
            }
            ("sys_arr_set", [array, index, value]) if index.is_number() => {
                if !self.fits(*array, *value) {
                    return Next::Exit;
                }
                self.as_int(1);
                self.apply(Inst::SetElement, 3, *array)
            }
            ("sys_arr_push", [array, value]) => {
                if !self.fits(*array, *value) {
                    return Next::Exit;
                }
                self.apply(Inst::Append, 2, *array)
            }
            (bare, kinds) if !crate::vm::is_vm_fn(bare) => self.math(raw, bare, kinds),
            _ => Next::Exit,
        }
    }

    fn math(&mut self, raw: &str, bare: &str, kinds: &[Kind]) -> Next {
        let Some(host) = self.world.host else {
            return Next::Exit;
        };
        // The VM tries the full name first.
        if raw != bare && host.fns.contains_key(raw) && !host.math.contains_key(raw) {
            return Next::Exit;
        }
        let function = host.math.get(raw).or_else(|| host.math.get(bare));
        if !kinds.iter().all(|k| k.is_number()) {
            return Next::Exit;
        }
        match (function, kinds) {
            (Some(MathFn::Sqrt), [_]) => {
                self.as_float(0);
                self.apply(Inst::FloatSqrt, 1, Kind::Float)
            }
            (Some(MathFn::One(f)), [_]) => {
                self.as_float(0);
                self.apply(Inst::MathOne(*f), 1, Kind::Float)
            }
            (Some(MathFn::Two(f)), [_, _]) => {
                self.as_float(1);
                self.as_float(0);
                self.apply(Inst::MathTwo(*f), 2, Kind::Float)
            }
            (Some(MathFn::ToFloat), [_]) => {
                self.as_float(0);
                Next::On
            }
            (Some(MathFn::ToInt), [_]) => {
                self.as_int(0);
                Next::On
            }
            _ => Next::Exit,
        }
    }
}
