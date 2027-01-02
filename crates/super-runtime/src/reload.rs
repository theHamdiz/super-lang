//! Programs whose code is replaced while they run.
//!
//! A [`Version`] is one state of the sources, compiled so that it can follow another: a function
//! that is still there keeps its number, and a number is never used for something else. A function
//! value therefore means the same function in every version. A lambda that was edited is a new
//! function; one that a running program still holds goes on with the code it was made from, and so
//! does a function that is gone or takes other parameters. Those numbers lead to the chunk they
//! came with ([`Version::home`]).
//!
//! A [`Session`] hands versions to the VMs of a program. Each VM moves on by itself, at a call:
//! see `vm/follow.rs`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use super_core::{Interner, SymId, names};
use super_frontend::ProjectAnalyze;
use super_frontend::ast::Module;
use super_frontend::routes::is_declaration;
use super_frontend::scopes::ModuleNames;
use super_frontend::sema::TypedModule;

use crate::bytecode::{Chunk, ELSEWHERE, Op};
use crate::compiler::{Compiler, Init, LiveCode};
use crate::reshape::Types;
use crate::value::Value;
use crate::vm::RunError;

/// Most functions that the versions of one program can have together.
const MOST_FUNCTIONS: usize = u16::MAX as usize;

/// What a function is for the versions after its own.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Identity {
    /// By its signature: the new version takes its place.
    Named(String),
    /// By its code, because it has no name.
    Code(u64),
}

/// A program as it was at one moment.
pub struct Version {
    pub(crate) number: u64,
    pub(crate) code: Arc<Chunk>,
    names: Arc<Interner>,
    module: Module,
    typed: Arc<TypedModule>,
    pub(crate) types: Types,
    pub(crate) inits: Vec<Init>,
    /// Functions that compute the default of a field, by struct and field.
    pub(crate) defaults: HashMap<(String, String), u16>,
    /// What they gave, once the version is in use.
    pub(crate) default_values: OnceLock<HashMap<(String, String), Value>>,
    pub(crate) first: Mutex<First>,
    /// Code of the functions that this version does not have.
    retired: Mutex<HashMap<u16, Arc<Chunk>>>,
    identities: HashMap<Identity, VecDeque<u16>>,
    module_names: ModuleNames,
    files: Vec<PathBuf>,
}

/// The bindings of a version. The first VM that gets to it computes them.
pub(crate) enum First {
    Open,
    Done(HashMap<SymId, Value>),
    Failed,
}

impl Version {
    /// Symbols and names for [`super_frontend::analyze_next_version`].
    pub fn seed(&self) -> (Interner, ModuleNames) {
        ((*self.names).clone(), self.module_names.clone())
    }

    /// What a host means by the global `name`: that of the entry file, and what a file uses
    /// without declaring it. Otherwise the one of the only file that has such a name.
    pub fn bindings_named(&self, name: &str) -> Vec<SymId> {
        let own = super_frontend::scopes::entry_name(name);
        let texts = [own.as_str(), name];
        let mut found: Vec<SymId> = (texts.iter())
            .filter_map(|text| self.names.lookup(text))
            .collect();
        let is_declared = |sym: &SymId| self.inits.iter().any(|init| init.name == *sym);
        if !found.iter().any(is_declared) {
            let plain = |sym: SymId| names::plain(self.names.resolve(sym));
            let mut others = (self.inits.iter()).filter(|init| plain(init.name) == name);
            if let (Some(only), None) = (others.next(), others.next()) {
                found.push(only.name);
            }
        }
        found
    }

    /// Compile an analyzed program without errors, to follow `before`.
    pub fn build(program: ProjectAnalyze, before: Option<&Version>) -> Result<Self, String> {
        let ProjectAnalyze {
            mut module,
            typed,
            mut interner,
            entry_dir,
            sources,
            mut files,
            names: module_names,
            ..
        } = program;
        let source = module.clone();
        let meta = crate::opt::optimize_module(&mut module, &typed, &mut interner);
        let typed = Arc::new(typed);
        let mut names = Arc::new(interner);
        let types = |names| Types::new(Arc::clone(&typed), names, before.map(|b| &b.types));
        // The compiler adds symbols, and the ids of the rest stay the same.
        let early = types(Arc::clone(&names));
        let code = Compiler::with_base(Arc::make_mut(&mut names), &typed, true, entry_dir)
            .with_opt_meta(meta)
            .compile_live(&module, &|owner, field| early.wants_default(owner, field));
        drop(early);
        let types = types(Arc::clone(&names));

        let LiveCode {
            mut chunk,
            mut declared,
            mut inits,
            defaults,
            embeds,
        } = code;
        files.extend(embeds);
        let text = |id: SymId| names.resolve(id).to_owned();
        for init in &inits {
            declared.insert(init.function, format!("{} =", text(init.name)));
        }
        for ((owner, field), idx) in &defaults {
            declared.insert(*idx, format!("{}.{} =", text(*owner), text(*field)));
        }
        let identities = identities(&chunk, &declared);
        crate::moves::mark_moves_live(&mut chunk, &names);

        let mut free = before.map_or_else(HashMap::new, |b| b.identities.clone());
        let mut total = before.map_or(0, |b| b.code.functions.len());
        let mut place = Vec::with_capacity(identities.len());
        for (identity, _) in &identities {
            let at = free.get_mut(identity).and_then(VecDeque::pop_front);
            let at = at.map_or(total, usize::from);
            total = total.max(at + 1);
            if total > MOST_FUNCTIONS {
                return Err(format!(
                    "the versions of this program have more than {MOST_FUNCTIONS} functions \
                     together; start it again"
                ));
            }
            place.push(at as u16);
        }
        // What is left over may come back, for example when an edit is undone.
        let mut known = free;
        for ((identity, _), at) in identities.iter().zip(&place) {
            let numbers = known.entry(identity.clone()).or_default();
            numbers.push_back(*at);
        }
        for init in &mut inits {
            init.function = place[usize::from(init.function)];
        }
        let defaults = defaults
            .into_iter()
            .map(|((owner, field), idx)| ((text(owner), text(field)), place[usize::from(idx)]))
            .collect();

        for op in &mut chunk.ops {
            if let Some(idx) = callee(op) {
                *idx = place[usize::from(*idx)];
            }
        }
        for kind in &mut chunk.drops.kinds {
            let kind = Arc::make_mut(kind);
            kind.function = kind.function.map(|idx| place[usize::from(idx)]);
        }
        let mut functions: Vec<_> = (0..total).map(|_| None).collect();
        let mut prints = vec![0; total];
        for ((f, at), (_, print)) in chunk.functions.drain(..).zip(&place).zip(&identities) {
            functions[usize::from(*at)] = Some(f);
            prints[usize::from(*at)] = *print;
        }
        let mut retired = HashMap::new();
        chunk.functions = (functions.into_iter().enumerate())
            .map(|(at, f)| {
                f.unwrap_or_else(|| {
                    // A number that is not in use here was given out before.
                    let before = before.expect("an earlier version");
                    let mut f = before.code.functions[at].clone();
                    let at = at as u16;
                    if f.entry != ELSEWHERE {
                        retired.insert(at, Arc::clone(&before.code));
                    } else if let Some(home) = lock(&before.retired).get(&at) {
                        retired.insert(at, Arc::clone(home));
                    }
                    f.entry = ELSEWHERE;
                    f
                })
            })
            .collect();
        chunk.prints = prints;
        chunk.sources = sources;

        Ok(Self {
            number: before.map_or(1, |b| b.number + 1),
            code: Arc::new(chunk),
            names,
            module: source,
            typed,
            types,
            inits,
            defaults,
            default_values: OnceLock::new(),
            first: Mutex::new(First::Open),
            retired: Mutex::new(retired),
            identities: known,
            module_names,
            files,
        })
    }

    /// Counts the versions of the program, from 1.
    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn names(&self) -> &Arc<Interner> {
        &self.names
    }

    pub fn typed(&self) -> &TypedModule {
        &self.typed
    }

    pub fn module(&self) -> &Module {
        &self.module
    }

    pub fn code(&self) -> &Chunk {
        &self.code
    }

    /// Everything the version was made from: sources, and files that they embed.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// The chunk with the code of a function.
    pub(crate) fn home(&self, function: usize) -> Option<Arc<Chunk>> {
        if self.code.functions.get(function)?.entry != ELSEWHERE {
            return Some(Arc::clone(&self.code));
        }
        lock(&self.retired).get(&(function as u16)).cloned()
    }

    pub(crate) fn is_state(&self, name: SymId) -> bool {
        self.typed.states.contains_key(&name) && !is_declaration(self.names.resolve(name))
    }

    /// Those of `functions` that only an older version has.
    pub(crate) fn any_retired(&self, functions: &HashSet<u16>) -> bool {
        let retired = lock(&self.retired);
        functions.iter().any(|f| retired.contains_key(f))
    }

    pub(crate) fn has_retired(&self) -> bool {
        !lock(&self.retired).is_empty()
    }

    /// Forget the code of functions that nothing refers to. `used` are the ones that values and
    /// running code mention.
    pub(crate) fn prune(&self, used: HashSet<u16>) {
        let mut retired = lock(&self.retired);
        let mut open: Vec<u16> = used.into_iter().collect();
        let mut kept = HashSet::new();
        while let Some(f) = open.pop() {
            if let Some(home) = retired.get(&f)
                && kept.insert(f)
            {
                open.extend(functions_of(home, usize::from(f)));
            }
        }
        retired.retain(|f, _| kept.contains(f));
    }
}

/// The function that an op names.
fn callee(op: &mut Op) -> Option<&mut u16> {
    match op {
        Op::Call(f, _)
        | Op::CallMut(f, _, _)
        | Op::MakeFn(f)
        | Op::MakeClosure(f, _)
        | Op::Spawn(f) => Some(f),
        _ => None,
    }
}

/// The functions that the code of `function` names.
pub(crate) fn functions_of(chunk: &Chunk, function: usize) -> Vec<u16> {
    let ops = &chunk.ops[body(chunk, function)];
    ops.iter()
        .filter_map(|op| callee(&mut op.clone()).copied())
        .collect()
}

/// Where the code of a function is: up to the next one.
fn body(chunk: &Chunk, function: usize) -> std::ops::Range<usize> {
    let start = chunk.functions[function].entry;
    let entries = chunk.functions.iter().map(|f| f.entry);
    let end = entries.filter(|e| *e > start && *e != ELSEWHERE).min();
    start as usize..end.map_or(chunk.ops.len(), |end| end as usize)
}

/// What every function of a new chunk is, and a hash of its own code.
fn identities(chunk: &Chunk, declared: &HashMap<u16, String>) -> Vec<(Identity, u64)> {
    let mut entries: Vec<usize> = chunk.functions.iter().map(|f| f.entry as usize).collect();
    entries.sort_unstable();
    let mut prints = Prints {
        chunk,
        declared,
        entries,
        done: vec![None; chunk.functions.len()],
    };
    (0..chunk.functions.len())
        .map(|f| {
            let print = prints.of(f);
            let name = declared.get(&(f as u16));
            let identity = name.map_or(Identity::Code(print), |n| Identity::Named(n.clone()));
            (identity, print)
        })
        .collect()
}

struct Prints<'a> {
    chunk: &'a Chunk,
    declared: &'a HashMap<u16, String>,
    entries: Vec<usize>,
    done: Vec<Option<u64>>,
}

impl Prints<'_> {
    /// A hash of what the function does. It does not depend on where the code is or on how
    /// functions are numbered.
    fn of(&mut self, function: usize) -> u64 {
        if let Some(print) = self.done[function] {
            return print;
        }
        // A lambda cannot name itself, but this must end in any case.
        self.done[function] = Some(0);
        let f = &self.chunk.functions[function];
        let start = f.entry as usize;
        let next = self.entries.partition_point(|e| *e <= start);
        let end = self
            .entries
            .get(next)
            .copied()
            .unwrap_or(self.chunk.ops.len());
        let mut hash = DefaultHasher::new();
        (f.arity, f.local_count, &f.mut_params).hash(&mut hash);
        for op in &self.chunk.ops[start..end] {
            let mut op = op.clone();
            if let Some(target) = op.jump_target_mut() {
                *target = target.wrapping_sub(start as u32);
            }
            if let Op::CallMut(_, _, id) = &mut op {
                self.chunk.mut_writebacks[usize::from(*id)].hash(&mut hash);
                *id = 0;
            }
            if let Op::LoadConst(at) = &mut op {
                format!("{:?}", self.chunk.consts[*at as usize]).hash(&mut hash);
                *at = 0;
            }
            if let Some(callee) = callee(&mut op) {
                match self.declared.get(callee) {
                    Some(name) => name.hash(&mut hash),
                    None => self.of(usize::from(*callee)).hash(&mut hash),
                }
                *callee = 0;
            }
            op.hash(&mut hash);
        }
        let print = hash.finish();
        self.done[function] = Some(print);
        print
    }
}

/// What became of a program's values when it took in a new version.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Each `state` that went on with its value.
    pub kept: Vec<String>,
    /// What started again with its first value although the program had one.
    pub reset: Vec<Reset>,
    /// Each `state` that holds a function whose code is not in the program any more: a lambda
    /// that was edited, or a function that is gone. It goes on with the code it was made from.
    pub old_functions: Vec<String>,
    /// Functions that are running, and were changed. They finish as they began.
    pub still_running: Vec<String>,
    /// How long the program stood still.
    pub pause: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reset {
    /// `world`, or `world.speed` for one field.
    pub name: String,
    pub reason: String,
}

/// What happened to a version that a [`Session`] offered.
pub enum Change<'a> {
    Active(&'a Report),
    /// Its bindings could not be computed. The program stays with the version it had.
    Failed(&'a RunError),
}

/// A running program: the newest version, for all of its tasks.
pub struct Session {
    newest: Mutex<Arc<Version>>,
    /// What the program ran before. Releasing it takes longer than the swap, so that is left to
    /// the thread that offers the next version.
    last: Mutex<Option<Arc<Version>>>,
    pub(crate) number: AtomicU64,
    pub(crate) on_change: Box<dyn Fn(Change) + Send + Sync>,
    /// Held by every VM of the program.
    pub(crate) crew: Arc<()>,
}

impl Session {
    pub fn new(first: Version, on_change: impl Fn(Change) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            number: AtomicU64::new(first.number),
            newest: Mutex::new(Arc::new(first)),
            last: Mutex::default(),
            on_change: Box::new(on_change),
            crew: Arc::default(),
        })
    }

    pub fn newest(&self) -> Arc<Version> {
        Arc::clone(&lock(&self.newest))
    }

    pub(crate) fn done_with(&self, version: Arc<Version>) {
        lock(&self.last).replace(version);
    }

    /// Let the program move on to `next`, which must have been built to follow [`Self::newest`].
    pub fn offer(&self, next: Version) {
        let number = next.number;
        let last = lock(&self.last).take();
        drop(last);
        *lock(&self.newest) = Arc::new(next);
        self.number.store(number, Ordering::Release);
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How a message calls a function.
pub(crate) fn function_name(chunk: &Chunk, function: usize, interner: &Interner) -> String {
    let f = &chunk.functions[function];
    let name = names::plain(interner.resolve(f.name));
    match f.owner {
        _ if name.starts_with("__lambda_") => "a lambda".to_owned(),
        _ if name.starts_with("__spawn_") => "a spawned task".to_owned(),
        Some(owner) => format!("{}.{name}", names::plain(interner.resolve(owner))),
        None => name.into_owned(),
    }
}
