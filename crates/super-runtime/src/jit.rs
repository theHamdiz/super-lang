//! Native code for hot functions and loops.
//!
//! The VM counts calls and rounds of loops. When a place gets hot, [`types`] follows the bytecode
//! from there on with the kinds of the values that are in the locals now, [`emit`] turns the
//! result into machine code in a single pass, for the processor in [`x64`] or [`a64`], and the VM
//! enters it whenever it comes to that place with values of the same kinds.
//!
//! Native code covers integers, floats, bools and dense arrays of numbers. It never reports an
//! error and never guesses: whatever it does not know, from printing to an index out of bounds,
//! it leaves to the VM. It writes down where each of its frames is, the VM makes ordinary frames
//! of them and goes on with the same op. So messages, traces and the limit on recursion have one
//! implementation.
//!
//! `SUPER_JIT=off` in the environment, or [`JitOptions::OFF`] for [`Vm::set_jit`], turns it off.
//!
//! [`Vm::set_jit`]: crate::vm::Vm::set_jit

#[cfg(any(test, target_arch = "aarch64"))]
mod a64;
mod asm;
mod emit;
pub(crate) mod exec;
#[cfg(test)]
mod tests;
mod types;
#[cfg(any(test, not(target_arch = "aarch64")))]
mod x64;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::bytecode::{CTag, Chunk, FunctionChunk, Op};
use crate::host::HostEnv;
use crate::value::Value;
use asm::{Asm, Code};
use emit::{Compiled, Layout, Output};
use exec::ExecutableBuffer;
use super_core::{Interner, SymId};
use types::{Bodies, Body, Earlier, Facts, Unit, World};

pub(crate) use emit::{Place, Site};
pub(crate) use types::{ITER_SLOTS, Iter, Key, Kind, Ret, Slot};

#[cfg(not(target_arch = "aarch64"))]
type Native = x64::X64;
#[cfg(target_arch = "aarch64")]
type Native = a64::A64;

/// When to compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitOptions {
    pub enabled: bool,
    /// Calls of a function, from the VM, after which it is compiled.
    pub calls: u32,
    /// Rounds of a loop after which it is compiled.
    pub rounds: u32,
}

impl JitOptions {
    pub const OFF: Self = Self {
        enabled: false,
        ..Self::DEFAULT
    };

    const DEFAULT: Self = Self {
        enabled: true,
        calls: 100,
        rounds: 200,
    };

    /// Everything that can be compiled is, the first time that it runs.
    pub const EAGER: Self = Self {
        enabled: true,
        calls: 0,
        rounds: 0,
    };

    /// `SUPER_JIT=off` (or `0`) turns the JIT off, and `SUPER_JIT_THRESHOLD=n` compiles after `n`
    /// calls or rounds.
    pub fn from_env() -> Self {
        let mut options = Self::DEFAULT;
        if std::env::var("SUPER_JIT").is_ok_and(|v| v == "off" || v == "0") {
            options.enabled = false;
        }
        let threshold = std::env::var("SUPER_JIT_THRESHOLD");
        if let Some(n) = threshold.ok().and_then(|v| v.parse().ok()) {
            (options.calls, options.rounds) = (n, n);
        }
        options
    }

    pub(crate) fn eager(self) -> bool {
        self.calls == 0
    }
}

impl Default for JitOptions {
    fn default() -> Self {
        Self::from_env()
    }
}

/// What the JIT of a VM has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitStats {
    /// Functions and loops that were compiled, each once for every set of kinds.
    pub compiled: usize,
    /// Size of their machine code.
    pub bytes: usize,
    /// Time spent on that, in nanoseconds.
    pub nanos: u64,
    /// How often the VM entered native code.
    pub runs: u64,
    /// How often native code left something to the VM.
    pub exits: u64,
}

/// A function, or a loop and what follows it, that was compiled for one set of kinds.
pub(crate) struct NativeFn {
    pub key: Key,
    pub entry: usize,
    pub trampoline: usize,
    pub layout: Layout,
    pub ret: Option<Ret>,
    pub ret_pc: u32,
    /// Number of locals. The slots of iterators follow.
    pub locals: usize,
    /// The code is right only while these globals have these values.
    pub constants: Vec<(SymId, Value)>,
    /// It has no loops and calls nothing.
    pub once: bool,
    /// Also so short that the way in and out costs more than it saves. Good for native callers.
    pub short: bool,
}

/// Compiled code of one program, shared by the VMs of its tasks.
#[derive(Default)]
pub(crate) struct Jit(Mutex<State>);

#[derive(Default)]
struct State {
    facts: Option<Arc<Facts>>,
    store: Store,
    /// Never freed before the JIT itself, because native code refers to other native code.
    buffers: Vec<ExecutableBuffer>,
    stats: JitStats,
}

#[derive(Default)]
struct Store {
    bodies: Bodies,
    /// Versions by what they are for; `None` for what is not worth compiling.
    versions: HashMap<Key, Option<usize>>,
    compiled: Vec<Arc<NativeFn>>,
    /// How many versions begin at a position.
    count: HashMap<u32, usize>,
    /// The function that each site belongs to.
    sites: Vec<(usize, Site)>,
}

/// For so many sets of kinds a function is compiled. After that it is probably one that takes
/// whatever there is.
const MAX_VERSIONS: usize = 6;

impl Earlier for Store {
    fn body(&mut self, world: &World<'_>, pc: u32) -> Option<Arc<Body>> {
        self.bodies.get(world.chunk, world.facts, pc)
    }

    fn version(&self, key: &Key) -> Option<Option<types::Known>> {
        if let Some(known) = self.versions.get(key) {
            return Some(known.and_then(|id| {
                let ret = self.compiled[id].ret.clone();
                ret.map(|ret| types::Known { id, ret })
            }));
        }
        let full = self.count.get(&key.pc).is_some_and(|n| *n >= MAX_VERSIONS);
        full.then_some(None)
    }
}

impl Jit {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn stats(&self) -> JitStats {
        self.state().stats
    }

    /// The locals of the body around `pc` that are read before they are written, and their
    /// number.
    pub fn body(&self, chunk: &Chunk, pc: u32) -> Option<Arc<Body>> {
        let state = &mut *self.state();
        let facts = state.facts.get_or_insert_with(|| Facts::new(chunk).into());
        state.store.bodies.get(chunk, facts, pc)
    }

    /// Native code for `key`, compiled now if need be. `None` when there is none to be had.
    pub fn version(
        &self,
        chunk: &Chunk,
        interner: &Interner,
        host: Option<&HostEnv>,
        globals: &HashMap<SymId, Value>,
        key: Key,
    ) -> Option<Arc<NativeFn>> {
        let state = &mut *self.state();
        if let Some(known) = state.store.versions.get(&key) {
            return known.map(|id| Arc::clone(&state.store.compiled[id]));
        }
        if state.store.count.get(&key.pc).copied().unwrap_or(0) >= MAX_VERSIONS {
            return None;
        }
        let begin = std::time::Instant::now();
        let facts = state.facts.get_or_insert_with(|| Facts::new(chunk).into());
        let world = World {
            chunk,
            interner,
            host,
            globals,
            facts: &Arc::clone(facts),
        };
        let id = types::analyze(&world, &mut state.store, key.clone())
            .and_then(|unit| state.install(chunk, unit));
        if id.is_none() {
            *state.store.count.entry(key.pc).or_default() += 1;
            state.store.versions.insert(key, None);
        }
        state.stats.nanos += begin.elapsed().as_nanos() as u64;
        id.map(|id| Arc::clone(&state.store.compiled[id]))
    }

    /// Call `f` with the function and the description of each of `sites`.
    pub fn with_sites(&self, sites: &[u64], mut f: impl FnMut(&Arc<NativeFn>, &Site)) {
        let state = self.state();
        for site in sites {
            let (function, site) = &state.store.sites[*site as usize];
            f(&state.store.compiled[*function], site);
        }
    }
}

impl State {
    /// Emit a unit and put it into memory. Returns the number of its first version.
    fn install(&mut self, chunk: &Chunk, unit: Unit) -> Option<usize> {
        let store = &mut self.store;
        let output = translate::<Native>(chunk, &unit, Code::default(), store)?;
        let Output {
            mut asm,
            trampoline,
            entries,
            layouts,
            sites,
        } = output;
        let buffer = ExecutableBuffer::new(&asm.code().bytes)?;
        let first = store.compiled.len();
        store
            .sites
            .extend(sites.into_iter().map(|site| (first + site.version, site)));
        let constants = constants(&unit, store);
        for ((version, entry), layout) in unit.versions.into_iter().zip(entries).zip(layouts) {
            let id = store.compiled.len();
            store.versions.insert(version.key.clone(), Some(id));
            *store.count.entry(version.key.pc).or_default() += 1;
            store.compiled.push(Arc::new(NativeFn {
                entry: buffer.address(entry),
                trampoline: buffer.address(trampoline),
                layout,
                ret_pc: version.ret_pc,
                locals: version.body.locals,
                constants: constants.clone(),
                once: version.is_straight(),
                short: version.is_straight() && version.len() < 8,
                ret: version.ret,
                key: version.key,
            }));
        }
        self.stats.compiled += store.compiled.len() - first;
        self.stats.bytes += asm.code().bytes.len();
        self.buffers.push(buffer);
        Some(first)
    }
}

fn translate<A: Asm>(chunk: &Chunk, unit: &Unit, code: Code, store: &Store) -> Option<Output<A>> {
    let done = |id: usize| {
        let known = &store.compiled[id];
        Compiled {
            address: known.entry,
            layout: known.layout.clone(),
            ret: known.ret.clone().expect("only functions that return"),
        }
    };
    emit::emit(chunk, unit, A::new(code), store.sites.len() as u64, &done)
}

/// The globals that a unit relies on, those of the functions it calls included.
fn constants(unit: &Unit, store: &Store) -> Vec<(SymId, Value)> {
    let mut all: Vec<(SymId, Value)> = Vec::new();
    let called = unit.versions.iter().flat_map(|v| v.callees());
    let own = unit.versions.iter().flat_map(|v| &v.constants);
    for (global, value) in called
        .flat_map(|id| &store.compiled[id].constants)
        .chain(own)
    {
        if !all.iter().any(|(g, _)| g == global) {
            all.push((*global, value.clone()));
        }
    }
    all
}

/// The machine code of every function of a program that can be compiled, and what is left to the
/// VM. When a program runs, the values that are there decide; here it is the declared types, or
/// else a guess.
pub fn listing(mut chunk: Chunk, interner: &Interner, host: Option<&HostEnv>) -> String {
    if !exec::SUPPORTED {
        return "; no native code: the JIT does not support this platform\n".into();
    }
    // As the VM does before it runs a program.
    crate::moves::mark_moves(&mut chunk, interner);
    let chunk = &chunk;
    let facts = Facts::new(chunk);
    let world = World {
        chunk,
        interner,
        host,
        globals: &module_constants(chunk),
        facts: &facts,
    };
    let mut out = format!("; native code for {}\n", std::env::consts::ARCH);
    for f in &chunk.functions {
        let name = super_core::names::plain(interner.resolve(f.name));
        // Each function on its own, so that the listing shows all that it needs.
        let mut store = Store::default();
        let Some(body) = store.body(&world, f.entry) else {
            let _ = writeln!(out, "\n{name}:\n  ; stays in the VM: it is too long");
            continue;
        };
        let params = likely_kinds(&world, f, &body);
        let _ = writeln!(out, "\n{name}({}):", types::names(&params));
        let key = body.key_for_call(f.entry, &params);
        let Some(unit) = types::analyze(&world, &mut store, key.clone()) else {
            let _ = writeln!(out, "  ; stays in the VM{}", first_exit(&world, key));
            continue;
        };
        match translate::<Native>(chunk, &unit, Code::listed(), &store) {
            Some(output) => write_listing(&mut out, &world, &unit, output),
            None => out.push_str("  ; stays in the VM: it is too long\n"),
        }
    }
    out
}

/// The declared kinds of the parameters. Where there is none, the kind with which most of the
/// function can be compiled.
fn likely_kinds(world: &World<'_>, f: &FunctionChunk, body: &Body) -> Vec<Slot> {
    let tag = |i: usize| f.param_tags.get(i).copied().unwrap_or_default();
    let mut params: Vec<Slot> = (0..usize::from(f.arity))
        .map(|i| match tag(i) {
            CTag::Str => Slot::Opaque,
            CTag::F64 => Slot::Is(Kind::Float),
            CTag::Bool => Slot::Is(Kind::Bool),
            CTag::ArrNum(super_core::Num::F32) => Slot::Is(Kind::Floats),
            CTag::ArrI64 | CTag::ArrNum(_) => Slot::Is(Kind::Ints),
            CTag::ArrF64 => Slot::Is(Kind::Floats),
            _ => Slot::Is(Kind::Int),
        })
        .collect();
    let first_exit = |params: &[Slot]| {
        let key = body.key_for_call(f.entry, params);
        types::first_exit(world, &mut Store::default(), key).unwrap_or(u32::MAX)
    };
    let mut best = first_exit(&params);
    for i in (0..params.len()).filter(|i| tag(*i) == CTag::Dyn) {
        for kind in [Kind::Floats, Kind::Ints, Kind::Float] {
            let before = std::mem::replace(&mut params[i], Slot::Is(kind));
            let exit = first_exit(&params);
            if exit > best {
                best = exit;
            } else {
                params[i] = before;
            }
        }
    }
    params
}

/// Why nothing came of `key`.
fn first_exit(world: &World<'_>, key: Key) -> String {
    let exit = types::first_exit(world, &mut Store::default(), key);
    exit.map_or_else(String::new, |pc| {
        format!(" because of {}", describe(world, pc))
    })
}

/// The op at `pc` in words that a listing can show.
fn describe(world: &World<'_>, pc: u32) -> String {
    let op = match world.chunk.ops.get(pc as usize) {
        Some(Op::CallHost(name, _)) => format!("`{}`", world.interner.resolve(*name)),
        Some(Op::LoadGlobal(name)) => format!("the global `{}`", world.interner.resolve(*name)),
        Some(op) => format!("{op:?}"),
        None => "the end".into(),
    };
    format!("{op} at op {pc}")
}

fn write_listing<A: Asm>(out: &mut String, world: &World<'_>, unit: &Unit, output: Output<A>) {
    let Output {
        mut asm, entries, ..
    } = output;
    let bytes = std::mem::take(&mut asm.code().bytes);
    let lines = asm.code().listing.take().unwrap_or_default();
    let ends: Vec<usize> = lines
        .iter()
        .filter(|line| !line.remark)
        .map(|line| line.at)
        .skip(1)
        .chain([bytes.len()])
        .collect();
    let mut ends = ends.into_iter();
    let exits: HashSet<u32> = unit
        .versions
        .iter()
        .flat_map(|v| &v.exits)
        .copied()
        .collect();
    let mut exits: Vec<_> = exits.into_iter().collect();
    exits.sort_unstable();
    for pc in exits {
        let _ = writeln!(out, "  ; left to the VM: {}", describe(world, pc));
    }
    for line in lines {
        if let Some(at) = entries.iter().position(|e| *e == line.at)
            && line.remark
            && line.text.ends_with(':')
        {
            let name = unit.versions[at].name(world);
            let _ = writeln!(out, "  ; {name}");
        }
        if line.remark {
            let _ = writeln!(out, "  {}", line.text);
            continue;
        }
        let end = ends.next().unwrap_or(bytes.len());
        let hex: String = bytes[line.at..end]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let _ = writeln!(out, "  {:05x}  {hex:<22}  {}", line.at, line.text);
    }
}

/// Globals that a program sets to a literal, as far as that can be seen without running it.
fn module_constants(chunk: &Chunk) -> HashMap<SymId, Value> {
    let pairs = chunk.ops.windows(2);
    pairs
        .filter_map(|pair| match pair {
            [Op::LoadConst(value), Op::StoreGlobal(global)] => {
                Some((*global, chunk.consts[*value as usize].clone()))
            }
            _ => None,
        })
        .collect()
}
