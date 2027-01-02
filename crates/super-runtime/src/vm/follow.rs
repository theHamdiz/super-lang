//! A VM that moves on to the next version of its program.
//!
//! The next call of a function runs its new version; a function that is running finishes with the
//! code it began with. So a VM can have frames of several versions at once: it notes where it
//! went from one chunk to another ([`Following::outer`]) and goes back when the call returns.
//!
//! Every task has its own copy of the globals, and with it its own moment to move on. The first
//! one computes the bindings of the new version; the others take them from there.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, TryLockError};
use std::time::Instant;

use super_core::{SymId, names};

use super::{Height, Vm, VmError, VmResult};
use crate::bytecode::{Chunk, ELSEWHERE};
use crate::host::HostEnv;
use crate::jit::JitOptions;
use crate::reload::{Change, First, Report, Reset, Session, Version, function_name, functions_of};
use crate::reshape::{Fresh, Reshape, functions_in};
use crate::sched::Scheduler;
use crate::value::Value;
use crate::vm::RunError;

pub(super) struct Following {
    session: Arc<Session>,
    version: Arc<Version>,
    /// Number of the newest version that this VM knows of. It may have failed to start.
    seen: u64,
    /// Calls that left their caller's chunk: the number of frames below the call, and the chunk
    /// to go back to.
    pub outer: Vec<(usize, Arc<Chunk>)>,
    /// Computes the bindings of `version`, and must not leave it.
    fixed: bool,
    _crew: Arc<()>,
}

impl Following {
    fn new(session: &Arc<Session>, version: &Arc<Version>, fixed: bool) -> Self {
        Self {
            session: Arc::clone(session),
            version: Arc::clone(version),
            seen: version.number,
            outer: Vec::new(),
            fixed,
            _crew: Arc::clone(&session.crew),
        }
    }
}

/// The bindings of `version` that tasks take over which come to it later. They have a value of
/// their own for each `state` that was there `before`; one that has to be dropped is not held here
/// as well, or it would outlive its replacement.
fn for_other_tasks(
    version: &Version,
    before: Option<&Version>,
    globals: &HashMap<SymId, Value>,
) -> HashMap<SymId, Value> {
    let drops = |v: &Version, name| v.code.drops.globals.contains(&name);
    let own = |name| {
        let old = before.unwrap_or(version);
        let state = version.is_state(name) && old.is_state(name);
        state && (drops(version, name) || drops(old, name))
    };
    let shared = globals.iter().filter(|(name, _)| !own(**name));
    shared.map(|(name, v)| (*name, v.clone())).collect()
}

impl Vm {
    /// Start the program of `session`: its bindings are computed, and `main` has not run.
    pub fn following(session: &Arc<Session>, host: Arc<HostEnv>) -> Result<Self, RunError> {
        let version = session.newest();
        let mut vm = Self::with_code(
            Arc::clone(&version.code),
            Arc::clone(version.names()),
            Scheduler::for_this_machine(),
        );
        vm.host = Some(host);
        vm.live = Some(Box::new(Following::new(session, &version, false)));
        let mut first = crate::reload::lock(&version.first);
        let (globals, _) = vm
            .compute(&version, None)
            .inspect_err(|_| *first = First::Failed)?;
        *first = First::Done(for_other_tasks(&version, None, &globals));
        drop(first);
        vm.globals = globals;
        vm.set_jit(JitOptions::from_env());
        Ok(vm)
    }

    /// The version that new calls run.
    pub fn version(&self) -> Option<&Arc<Version>> {
        self.live.as_ref().map(|live| &live.version)
    }

    /// Move on to the newest version now, if there is one that this VM has not seen.
    pub fn catch_up(&mut self) -> Option<Result<Report, RunError>> {
        if !self.update_due() {
            return None;
        }
        let mut change = None;
        super::report(self.in_program(|vm| {
            change = vm.take_in();
            Ok(())
        }));
        change
    }

    /// Let go of what a failed run left behind. The globals stay as they are.
    pub fn abandon(&mut self) {
        super::report(self.in_program(|vm| {
            vm.clear();
            Ok(())
        }));
    }

    /// Go on where the program was before the host called into it again.
    pub(super) fn back_to(&mut self, outer: Height) {
        self.ip = outer.ip;
        self.stack.truncate(outer.stack);
        self.locals.truncate(outer.locals);
        self.call_frames.truncate(outer.frames);
        self.iter_stack.truncate(outer.iters);
        self.scope_stack.truncate(outer.scopes);
        if let Some(live) = &mut self.live {
            live.outer.retain(|(depth, _)| *depth < outer.frames);
        }
        self.chunk = outer.chunk;
        self.lent_outside = outer.lent_outside;
    }

    pub(super) fn clear(&mut self) {
        self.stack.clear();
        self.locals.clear();
        self.call_frames.clear();
        self.iter_stack.clear();
        self.scope_stack.clear();
        self.task_trace.clear();
        if let Some(live) = &mut self.live {
            live.outer.clear();
        }
    }

    #[inline]
    pub(super) fn update_due(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| l.session.number.load(Ordering::Relaxed) != l.seen && !l.fixed)
    }

    /// Whether the running function is one of an older version.
    #[inline]
    pub(super) fn outdated(&self) -> bool {
        (self.live.as_ref()).is_some_and(|l| !Arc::ptr_eq(&self.chunk, &l.version.code))
    }

    /// Before a statement that moves a global out: the last moment for a new version, and whether
    /// the global has to be copied because new functions may look at it before it is replaced.
    #[inline]
    pub(super) fn must_copy_global(&mut self) -> bool {
        if self.live.is_none() {
            return false;
        }
        self.look_for_update();
        self.outdated()
    }

    fn look_for_update(&mut self) {
        // A global that is moved out at this moment has no value to take along.
        if self.lent.is_empty() && self.update_due() {
            let change = self.take_in();
            let Some(live) = &self.live else { return };
            match &change {
                Some(Ok(report)) => (live.session.on_change)(Change::Active(report)),
                Some(Err(e)) => (live.session.on_change)(Change::Failed(e)),
                None => {}
            }
        }
    }

    /// Get ready for a call of `function`, whose arguments are the last `arity` values on the
    /// stack: move on if there is a new version, and go to the chunk that has its code.
    #[inline]
    pub(super) fn go_to(&mut self, function: usize, arity: usize) -> VmResult<()> {
        if self.live.is_none() {
            return Ok(());
        }
        self.look_for_update();
        let Some(live) = &self.live else {
            return Ok(());
        };
        let here = Arc::ptr_eq(&self.chunk, &live.version.code)
            && (live.version.code.functions.get(function)).is_some_and(|f| f.entry != ELSEWHERE);
        if here {
            return Ok(());
        }
        self.go_elsewhere(function, arity)
    }

    #[cold]
    fn go_elsewhere(&mut self, function: usize, arity: usize) -> VmResult<()> {
        let home = self.home(function)?;
        if Arc::ptr_eq(&home, &self.chunk) {
            return Ok(());
        }
        let first = self.stack.len().saturating_sub(arity);
        for at in first..self.stack.len() {
            let v = std::mem::take(&mut self.stack[at]);
            self.stack[at] = self.arrive(v);
        }
        let from = self.run_code(home);
        let depth = self.call_frames.len();
        if let Some(live) = &mut self.live
            && depth > 0
        {
            live.outer.push((depth, from));
        }
        Ok(())
    }

    pub(super) fn home(&self, function: usize) -> VmResult<Arc<Chunk>> {
        let home = match &self.live {
            Some(live) => live.version.home(function),
            None => Some(Arc::clone(&self.chunk)),
        };
        home.ok_or_else(|| VmError::Runtime(format!("bad function index {function}")))
    }

    /// After a return: whether the caller has another chunk than the function had. This VM is
    /// back in it then, and values that cross over must [`Self::arrive`].
    #[inline]
    pub(super) fn come_back(&mut self) -> bool {
        let depth = self.call_frames.len();
        let Some(live) = &mut self.live else {
            return false;
        };
        if live.outer.last().is_none_or(|(below, _)| *below != depth) {
            return false;
        }
        if let Some((_, chunk)) = live.outer.pop() {
            self.run_code(chunk);
        }
        true
    }

    /// The only place where a running VM gets another chunk. Native code belongs to one chunk:
    /// see `Vm::enter`.
    fn run_code(&mut self, chunk: Arc<Chunk>) -> Arc<Chunk> {
        std::mem::replace(&mut self.chunk, chunk)
    }

    /// `v` as the newest version has it, when it comes from code that may be older.
    #[inline]
    pub(super) fn arrive(&self, v: Value) -> Value {
        match &self.live {
            Some(live) if live.version.types.changed => adapt(&live.version, v),
            _ => v,
        }
    }

    /// The state for a task of this VM, together with the chunk that has its code.
    pub(super) fn follow_too(&self, task: usize) -> VmResult<(Arc<Chunk>, Option<Following>)> {
        let live = self.live.as_ref();
        let live = live.map(|l| Following::new(&l.session, &l.version, false));
        Ok((self.home(task)?, live))
    }

    /// The chunk of the code at a call depth.
    pub(super) fn chunk_at(&self, depth: usize) -> &Chunk {
        let outer = self.live.as_ref().map_or(&[][..], |live| &live.outer);
        let at = outer.iter().find(|(below, _)| *below >= depth);
        at.map_or(&self.chunk, |(_, chunk)| chunk)
    }

    /// Take over the newest version. `None` when another task is at it right now, or when it is
    /// known not to start.
    #[cold]
    fn take_in(&mut self) -> Option<Result<Report, RunError>> {
        let started = Instant::now();
        let live = self.live.as_mut()?;
        let next = live.session.newest();
        let before = Arc::clone(&live.version);
        let mut first = match next.first.try_lock() {
            Ok(first) => first,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            // It may be waiting for something that this VM does. The next call tries again.
            Err(TryLockError::WouldBlock) => return None,
        };
        let (globals, report) = match &*first {
            First::Failed => {
                live.seen = next.number;
                return None;
            }
            First::Done(known) => (self.copy(&next, known), None),
            First::Open => match self.compute(&next, Some(started)) {
                Ok((globals, report)) => {
                    *first = First::Done(for_other_tasks(&next, Some(&before), &globals));
                    (globals, Some(report))
                }
                Err(e) => {
                    *first = First::Failed;
                    if let Some(live) = &mut self.live {
                        live.seen = next.number;
                    }
                    return Some(Err(e));
                }
            },
        };
        drop(first);
        // Older code that still runs may use what is not defined any more.
        self.globals.extend(globals);
        self.broken.clear();
        self.interner = Arc::clone(next.names());
        if let Some(live) = &mut self.live {
            live.seen = next.number;
            let old = std::mem::replace(&mut live.version, Arc::clone(&next));
            // Nobody takes this over any more, and what it holds has to be dropped in time.
            if let Ok(mut first) = old.first.try_lock() {
                *first = First::Failed;
            }
            live.session.done_with(old);
        }
        if self.call_frames.is_empty() {
            self.run_code(Arc::clone(&next.code));
        }
        self.forget_unused(&next);
        report.map(|mut report| {
            report.pause = started.elapsed();
            Ok(report)
        })
    }

    /// A VM beside this one that runs the code of `next`.
    fn on_version(&self, next: &Arc<Version>, live: &Following) -> Self {
        let mut fresh = Self::with_code(
            Arc::clone(&next.code),
            Arc::clone(next.names()),
            Arc::clone(&self.sched),
        );
        fresh.host.clone_from(&self.host);
        fresh.output.clone_from(&self.output);
        fresh.tests_passed = Arc::clone(&self.tests_passed);
        fresh.live = Some(Box::new(Following::new(&live.session, next, true)));
        fresh
    }

    /// The bindings of `next`: each `state` with the value it has here, as far as that fits, and
    /// everything else computed anew.
    fn compute(
        &self,
        next: &Arc<Version>,
        since: Option<Instant>,
    ) -> Result<(HashMap<SymId, Value>, Report), RunError> {
        let Some(live) = &self.live else {
            return Ok(Default::default());
        };
        let before = &live.version;
        let mut fresh = self.on_version(next, live);
        let mut report = Report::default();
        let mut cells = Vec::new();
        let mut defaults = HashMap::new();
        let types_differ = since.is_some() && next.types.differ_from(&before.types);
        for init in &next.inits {
            let old = self.globals.get(&init.name).filter(|_| {
                since.is_some() && next.is_state(init.name) && before.is_state(init.name)
            });
            let name = next.names().resolve(init.name);
            let shown = || names::plain(name).into_owned();
            let mut source = NewValues {
                vm: &mut fresh,
                version: next,
                init: usize::from(init.function),
                first: None,
                defaults: &mut defaults,
                failed: None,
            };
            let mut kept = None;
            if let Some(old) = old {
                let fit = if self.broken.contains(&init.name) {
                    Err("the program failed while it was being changed".to_owned())
                } else if let (Some(was), Some(ty)) =
                    (before.types.state(init.name), next.types.state(init.name))
                    && (types_differ
                        || next.types.have_conditions()
                        || before.types.text(was) != next.types.text(ty))
                {
                    let arity = |f: u16| {
                        let f = next.code.functions.get(usize::from(f));
                        f.map(|f| usize::from(f.arity))
                    };
                    let mut reshape =
                        Reshape::new(&next.types, Some(&before.types), &arity, &mut source);
                    let fit = reshape.state(name, old, was, ty);
                    if fit.is_ok() {
                        cells.append(&mut reshape.cells);
                        let lost = reshape.lost.drain(..);
                        report
                            .reset
                            .extend(lost.map(|(name, reason)| Reset { name, reason }));
                    }
                    fit.map(|new| new.unwrap_or_else(|| old.clone()))
                } else {
                    Ok(old.clone())
                };
                match fit {
                    Ok(v) => {
                        report.kept.push(shown());
                        kept = Some(v);
                    }
                    Err(reason) => report.reset.push(Reset {
                        name: shown(),
                        reason,
                    }),
                }
            }
            let value = kept.or_else(|| source.first());
            if let Some(e) = source.failed {
                return Err(fresh.failure(e));
            }
            fresh
                .globals
                .insert(init.name, value.unwrap_or(Value::Null));
        }
        let mut rest = NewValues {
            vm: &mut fresh,
            version: next,
            init: 0,
            first: None,
            defaults: &mut defaults,
            failed: None,
        };
        for (label, field) in next.defaults.keys() {
            let _ = rest.default(label, field);
        }
        if let Some(e) = rest.failed {
            return Err(fresh.failure(e));
        }
        // From here on nothing can fail, and the running program may see the changes.
        let _ = next.default_values.set(defaults);
        for (cell, v) in cells {
            cell.store(v);
        }
        if since.is_some() {
            self.note_old_code(next, &fresh.globals, &mut report);
        }
        Ok((std::mem::take(&mut fresh.globals), report))
    }

    /// The same for a task that comes after the first: it has values of its own for each `state`.
    /// One that breaks the condition of its type now gets the value that the first task has.
    fn copy(&self, next: &Arc<Version>, known: &HashMap<SymId, Value>) -> HashMap<SymId, Value> {
        let mut globals = known.clone();
        let live = self.live.as_ref();
        let mut checks = live.filter(|_| next.types.have_conditions()).map(|live| {
            let mut fresh = self.on_version(next, live);
            fresh.globals.clone_from(known);
            fresh
        });
        for (name, own) in &self.globals {
            // What is not known is a value that every task has to have itself.
            let use_own = !self.broken.contains(name) || !known.contains_key(name);
            if next.is_state(*name) && use_own {
                let own = match next.types.changed {
                    true => adapt(next, own.clone()),
                    false => own.clone(),
                };
                if let Some(vm) = &mut checks
                    && let Some(ty) = next.types.state(*name)
                    && known.contains_key(name)
                {
                    let mut defaults = HashMap::new();
                    let mut source = NewValues {
                        vm,
                        version: next,
                        init: 0,
                        first: None,
                        defaults: &mut defaults,
                        failed: None,
                    };
                    let mut reshape = Reshape::new(&next.types, None, &|_| None, &mut source);
                    if reshape.state("", &own, ty, ty).is_err() {
                        continue;
                    }
                }
                globals.insert(*name, own);
            }
        }
        globals
    }

    fn note_old_code(&self, next: &Version, globals: &HashMap<SymId, Value>, report: &mut Report) {
        if next.has_retired() {
            for init in next.inits.iter().filter(|init| init.state) {
                let mut found = HashSet::new();
                if let Some(v) = globals.get(&init.name) {
                    functions_in(v, &mut found);
                }
                if next.any_retired(&found) {
                    let name = names::plain(next.names().resolve(init.name));
                    report.old_functions.push(name.into_owned());
                }
            }
        }
        for (chunk, function) in self.running() {
            let print = |c: &Chunk| c.prints.get(function).copied();
            let gone = next.code.functions[function].entry == ELSEWHERE;
            if gone || print(chunk) != print(&next.code) {
                let name = function_name(chunk, function, &self.interner);
                if !report.still_running.contains(&name) {
                    report.still_running.push(name);
                }
            }
        }
    }

    /// The functions on the call stack, outermost first.
    fn running(&self) -> impl Iterator<Item = (&Chunk, usize)> {
        let returns = self.call_frames.iter().skip(1).map(|f| f.return_ip);
        let ips = returns.chain((!self.call_frames.is_empty()).then_some(self.ip));
        ips.enumerate().filter_map(|(i, ip)| {
            let chunk = self.chunk_at(i + 1);
            Some((chunk, chunk.function_at(ip.saturating_sub(1))?))
        })
    }

    /// Let go of the code of old functions that nothing can call any more.
    fn forget_unused(&self, next: &Version) {
        let Some(live) = &self.live else { return };
        // Another task may hold any of them: the session and this VM must be the only two.
        if !next.has_retired() || Arc::strong_count(&live.session.crew) > 2 {
            return;
        }
        let mut used = HashSet::new();
        for (chunk, function) in self.running() {
            used.extend(functions_of(chunk, function));
        }
        let iterated = self.iter_stack.iter().map(|it| &it.items);
        let mut values = (self.globals.values())
            .chain(&self.stack)
            .chain(&self.locals)
            .chain(iterated);
        if values.all(|v| functions_in(v, &mut used))
            && self.iter_stack.iter().all(|it| it.chan.is_none())
        {
            next.prune(used);
        }
    }
}

/// `v` with the shape that its types have in `version`. What does not fit stays as it is, and
/// the code that uses it says what is wrong.
fn adapt(version: &Version, v: Value) -> Value {
    struct Known<'a>(&'a Version);
    impl Fresh for Known<'_> {
        fn first(&mut self) -> Option<Value> {
            None
        }
        fn default(&mut self, label: &str, field: &str) -> Option<Value> {
            let known = self.0.default_values.get()?;
            known.get(&(label.to_owned(), field.to_owned())).cloned()
        }
        fn holds(&mut self, _: SymId, _: &Value) -> bool {
            true
        }
    }
    let mut known = Known(version);
    let mut reshape = Reshape::new(&version.types, None, &|_| None, &mut known);
    let new = reshape.any(&v);
    for (cell, new) in reshape.cells {
        cell.store(new);
    }
    new.unwrap_or(v)
}

/// First values and defaults, computed by the new version when they are needed.
struct NewValues<'a> {
    vm: &'a mut Vm,
    version: &'a Version,
    init: usize,
    first: Option<Option<Value>>,
    defaults: &'a mut HashMap<(String, String), Value>,
    failed: Option<VmError>,
}

impl NewValues<'_> {
    fn compute(&mut self, function: usize) -> Option<Value> {
        if self.failed.is_some() {
            return None;
        }
        match self.vm.call_index(function, Vec::new()) {
            Ok(v) => Some(v),
            Err(e) => {
                self.failed = Some(e);
                None
            }
        }
    }
}

impl Fresh for NewValues<'_> {
    fn first(&mut self) -> Option<Value> {
        if self.first.is_none() {
            self.first = Some(self.compute(self.init));
        }
        self.first.clone().flatten()
    }

    fn default(&mut self, label: &str, field: &str) -> Option<Value> {
        let key = (label.to_owned(), field.to_owned());
        if let Some(v) = self.defaults.get(&key) {
            return Some(v.clone());
        }
        let v = self.compute(usize::from(*self.version.defaults.get(&key)?))?;
        self.defaults.insert(key, v.clone());
        Some(v)
    }

    fn holds(&mut self, name: SymId, v: &Value) -> bool {
        let names = self.version.names();
        let check = self.version.code.functions.iter().position(|f| {
            f.owner == Some(name) && names.resolve(f.name) == "holds" && f.entry != ELSEWHERE
        });
        // A condition that fails is not met either.
        check.is_none_or(|check| {
            let holds = self.vm.call_index(check, vec![v.clone()]);
            matches!(holds, Ok(Value::Bool(true)))
        })
    }
}
