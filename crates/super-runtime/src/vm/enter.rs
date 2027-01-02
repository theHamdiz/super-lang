//! The way from the VM into native code and back.
//!
//! Both sides agree on frames only here. On the way in, the locals that native code will read are
//! copied to its frame, and arrays move there. If it returns, its result goes on the stack, and
//! the VM executes the `Return` itself. If it gives up, each of its frames becomes one of the VM.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{CallFrame, IterState, MAX_CALL_DEPTH, Vm};
use crate::apart::apart;
use crate::bytecode::{Chunk, Op};
use crate::jit::exec::{self, MAX_DEPTH, Memory};
use crate::jit::{
    ITER_SLOTS, Iter, Jit, JitOptions, JitStats, Key, Kind, NativeFn, Place, Site, Slot,
};
use crate::value::Value;

/// What a VM knows about its hot places.
pub(super) struct Hot {
    options: JitOptions,
    /// The program that all of this is about.
    chunk: Arc<Chunk>,
    jit: Arc<Jit>,
    /// For each op how often the VM came to it as a function or loop, until it is hot. Then
    /// `READY` plus the number of its [`Spot`], or `NEVER`.
    counts: Vec<u32>,
    spots: Vec<Spot>,
    /// Made when native code runs for the first time.
    memory: Option<Memory>,
    runs: u64,
    exits: u64,
}

/// Where native code begins.
#[derive(Default)]
struct Spot {
    versions: Vec<Arc<NativeFn>>,
    /// Attempts to get another version that failed.
    misses: u32,
    /// Exits from code without loops and calls, less the times when it returned.
    strikes: u32,
}

const READY: u32 = 1 << 31;
const NEVER: u32 = u32::MAX;

/// After so many misses the versions that there are have to do.
const MAX_MISSES: u32 = 4;

/// Code that runs through once and then gives up, so many times more often than not, does not
/// save more than the way in and out costs.
const MAX_STRIKES: u32 = 16;

impl Hot {
    fn new(options: JitOptions, chunk: Arc<Chunk>, jit: Arc<Jit>) -> Self {
        Self {
            options,
            counts: vec![0; chunk.ops.len()],
            chunk,
            jit,
            spots: Vec::new(),
            memory: None,
            runs: 0,
            exits: 0,
        }
    }

    pub fn options(&self) -> JitOptions {
        self.options
    }

    /// The same code for a VM on another thread, with counts of its own.
    pub fn for_task(&self) -> Self {
        apart(|| Self::new(self.options, Arc::clone(&self.chunk), Arc::clone(&self.jit)))
    }

    /// Count one more arrival at `pc`. Whether to try native code now.
    fn count(&mut self, pc: usize, limit: u32) -> bool {
        let Some(count) = self.counts.get_mut(pc) else {
            return false;
        };
        if *count >= READY {
            return *count != NEVER;
        }
        if *count < limit {
            *count += 1;
            return false;
        }
        *count = READY + self.spots.len() as u32;
        self.spots.push(Spot::default());
        true
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        apart(|| self.hot = None);
    }
}

impl Vm {
    /// Say when to use native code. What was compiled so far is forgotten.
    pub fn set_jit(&mut self, options: JitOptions) {
        let on = options.enabled && exec::SUPPORTED && self.law.is_none();
        let hot = || Hot::new(options, Arc::clone(&self.chunk), Arc::default());
        apart(|| self.hot = on.then(|| Box::new(hot())));
    }

    pub fn jit_stats(&self) -> JitStats {
        self.hot
            .as_ref()
            .map_or_else(JitStats::default, |hot| JitStats {
                runs: hot.runs,
                exits: hot.exits,
                ..hot.jit.stats()
            })
    }

    /// `ip` is where a function begins that was just called.
    #[inline]
    pub(super) fn at_entry(&mut self) {
        if let Some(hot) = &mut self.hot
            && hot.count(self.ip, hot.options.calls)
        {
            self.enter();
        }
    }

    /// `ip` is where another round of a loop begins.
    #[inline]
    pub(super) fn at_loop(&mut self) {
        if let Some(hot) = &mut self.hot
            && hot.count(self.ip, hot.options.rounds)
        {
            self.enter();
        }
    }

    /// Run native code from `ip` on, if there is any for the values at hand.
    #[inline(never)]
    fn enter(&mut self) {
        // A read of a broken global has to fail, and native code would not notice. And its calls
        // go to the code that it was compiled with, not to a newer version.
        if !self.broken.is_empty() || self.outdated() || self.update_due() {
            return;
        }
        let Some(mut hot) = self.hot.take() else {
            return;
        };
        if !Arc::ptr_eq(&hot.chunk, &self.chunk) {
            return self.set_jit(hot.options);
        }
        if let Some(version) = apart(|| self.native_code(&mut hot)) {
            self.run_native(&mut hot, version);
        }
        self.hot = Some(hot);
    }

    /// Which version of the spot at `ip` is for the values at hand.
    fn native_code(&self, hot: &mut Hot) -> Option<usize> {
        let count = &mut hot.counts[self.ip];
        let spot = &mut hot.spots[(*count - READY) as usize];
        let known = spot.versions.iter().position(|n| self.is_for_now(n));
        if known.is_some() {
            return known;
        }
        if spot.misses >= MAX_MISSES {
            if spot.versions.is_empty() {
                *count = NEVER;
            }
            return None;
        }
        let native = self.key(&hot.jit).and_then(|key| {
            let (chunk, host) = (&self.chunk, self.host.as_deref());
            hot.jit
                .version(chunk, &self.interner, host, &self.globals, key)
        });
        match native {
            Some(native) if !native.short || hot.options.eager() => {
                // It may rely on other values of globals than those of now.
                let fits = self.is_for_now(&native);
                spot.misses += u32::from(!fits);
                fits.then(|| {
                    spot.versions.push(native);
                    spot.versions.len() - 1
                })
            }
            _ => {
                spot.misses += 1;
                None
            }
        }
    }

    /// Whether there is a call that native code can return from. Leaving a `scope` early means
    /// to wait for its tasks, which is for the VM.
    fn is_framed(&self) -> bool {
        let frame = self.call_frames.last();
        frame.is_some_and(|f| f.scope_depth == self.scope_stack.len())
    }

    /// The loops that `ip` is in, from the innermost out to one that native code does not know.
    fn loops(&self) -> impl Iterator<Item = Iter> {
        let first = self.call_frames.last().map_or(0, |f| f.iter_depth);
        let mine = self.iter_stack.get(first..).unwrap_or_default();
        mine.iter().rev().map_while(|it| {
            if it.range.is_some() {
                return Some(Iter::Range);
            }
            if it.chan.is_some() || it.ext.is_some() {
                return None;
            }
            let kind = Kind::of(&it.items).filter(|kind| kind.is_array());
            kind.map(Iter::Over)
        })
    }

    /// What native code from `ip` on has to be compiled for.
    fn key(&self, jit: &Jit) -> Option<Key> {
        let pc = self.ip as u32;
        let body = jit.body(&self.chunk, pc)?;
        let base = self.locals_base();
        let locals = (0..body.locals).map(|slot| {
            if !body.is_live(pc, slot) {
                return Slot::Dead;
            }
            let value = self.locals.get(base + slot);
            Kind::of(value.unwrap_or(&Value::Null)).map_or(Slot::Opaque, Slot::Is)
        });
        let mut iters: Vec<Iter> = self.loops().collect();
        iters.reverse();
        Some(Key {
            pc,
            framed: self.is_framed(),
            locals: locals.collect(),
            iters,
        })
    }

    /// Whether `native` was compiled for what the locals and globals hold now.
    fn is_for_now(&self, native: &NativeFn) -> bool {
        let base = self.locals_base();
        let key = &native.key;
        let fits = |(slot, known): (usize, &Slot)| {
            let value = || self.locals.get(base + slot).unwrap_or(&Value::Null);
            match known {
                Slot::Dead => true,
                Slot::Opaque => Kind::of(value()).is_none(),
                Slot::Is(kind) => Kind::of(value()) == Some(*kind),
            }
        };
        key.framed == self.is_framed()
            && self.loops().eq(key.iters.iter().rev().copied())
            && key.locals.iter().enumerate().all(fits)
            && native.constants.iter().all(|(global, value)| {
                let now = self.globals.get(global);
                now.is_some_and(|now| is_same(now, value))
            })
    }

    fn run_native(&mut self, hot: &mut Hot, version: usize) {
        hot.runs += 1;
        let pc = self.ip;
        let spot = &mut hot.spots[(hot.counts[pc] - READY) as usize];
        let native = &spot.versions[version];
        let memory = hot.memory.get_or_insert_with(|| apart(Memory::new));
        let room = MAX_CALL_DEPTH.saturating_sub(self.call_frames.len());
        memory.context.depth_left = room.min(MAX_DEPTH) as i64;
        let base = self.locals_base();
        for (slot, known) in native.key.locals.iter().enumerate() {
            let Slot::Is(kind) = known else {
                continue;
            };
            if let Some(local) = self.locals.get_mut(base + slot) {
                let value = if kind.is_array() {
                    std::mem::take(local)
                } else {
                    local.clone()
                };
                memory.put(native.layout.local(slot) as usize, value);
            }
        }
        let loops = self.iter_stack.len() - native.key.iters.len();
        for (index, it) in self.iter_stack.drain(loops..).enumerate() {
            let slots = match it.range {
                Some((next, end, start)) => [next, end, start].map(Value::Int),
                None => [Value::Int(it.index as i64), it.items, Value::Null],
            };
            let slot = native.locals + index * ITER_SLOTS;
            for (at, value) in slots.into_iter().enumerate() {
                memory.put(native.layout.local(slot + at) as usize, value);
            }
        }
        // SAFETY: the code is from `hot.jit`, which lives as long as `hot`, `enter` saw that it is
        // for this chunk, and the frame holds what `is_for_now` found to be of the kinds in its
        // key.
        let returned = unsafe { exec::run(native.trampoline, native.entry, memory) };
        let asserts = memory.context.asserts as usize;
        if asserts > 0 {
            self.tests_passed.fetch_add(asserts, Ordering::Relaxed);
        }
        if returned {
            self.leave_native(memory, native);
            spot.strikes = spot.strikes.saturating_sub(1);
            return;
        }
        hot.exits += 1;
        let crowded = self.resume(memory, &hot.jit);
        if crowded || !native.once || hot.options.eager() {
            return;
        }
        spot.strikes += 1;
        if spot.strikes > MAX_STRIKES {
            hot.counts[pc] = NEVER;
        }
    }

    /// Native code returned. The `Return` of the VM does the rest.
    fn leave_native(&mut self, memory: &Memory, native: &NativeFn) {
        let Some(ret) = &native.ret else {
            return;
        };
        let base = self.locals_base();
        for (param, kind) in &ret.params {
            let at = native.layout.local((*param).into()) as usize;
            // SAFETY: native code leaves the parameters it returns in their places.
            let value = unsafe { memory.take(at, *kind) };
            self.set_local(base + usize::from(*param), value);
        }
        // SAFETY: it returned a value of this kind.
        self.stack.push(unsafe { memory.result(ret.kind) });
        self.ip = native.ret_pc as usize;
    }

    fn set_local(&mut self, at: usize, value: Value) {
        if at >= self.locals.len() {
            self.locals.resize(at + 1, Value::Null);
        }
        self.locals[at] = value;
    }

    /// Native code gave up. Go on where it stopped, in frames of the VM. True when it only ran
    /// out of room for more calls.
    fn resume(&mut self, memory: &Memory, jit: &Jit) -> bool {
        let unwound = memory.context.unwound as usize;
        let outermost_first: Vec<u64> = memory.context.sites[..unwound]
            .iter()
            .rev()
            .copied()
            .collect();
        let mut frame = 0;
        let mut crowded = false;
        jit.with_sites(&outermost_first, |native, site| {
            self.resume_frame(memory, native, site, frame);
            frame += native.layout.words as usize;
            crowded = site.crowded;
            self.ip = site.pc as usize;
            let Some(back) = site.call else {
                return;
            };
            let writebacks = back.and_then(|id| self.chunk.mut_writebacks.get(usize::from(id)));
            let (Op::Call(function, _) | Op::CallMut(function, ..)) = self.chunk.ops[self.ip]
            else {
                unreachable!("only calls make frames");
            };
            self.call_frames.push(CallFrame {
                function: function.into(),
                return_ip: site.pc as usize + 1,
                locals_base: self.locals.len(),
                writebacks: writebacks.cloned().unwrap_or_default(),
                iter_depth: self.iter_stack.len(),
                stack_base: self.stack.len(),
                scope_depth: self.scope_stack.len(),
            });
        });
        crowded
    }

    /// Bring the values of one native frame, whose words begin at `frame`, into the current
    /// frame of the VM.
    fn resume_frame(&mut self, memory: &Memory, native: &NativeFn, site: &Site, frame: usize) {
        let base = self.locals_base();
        let local = |slot: usize| frame + native.layout.local(slot) as usize;
        if self.locals.len() < base + native.locals {
            self.locals.resize(base + native.locals, Value::Null);
        }
        // Values that moved out of a local but not out of its place come first, although nothing
        // here writes to the native frame.
        for (kind, place) in &site.stack {
            let value = match *place {
                // SAFETY: the site says what is where, and names no array twice.
                Place::Frame(word) => unsafe { memory.take(frame + word as usize, *kind) },
                // SAFETY: as above.
                Place::Moved(slot) => unsafe { memory.take(local(slot.into()), *kind) },
                Place::Const(bits) => Kind::value(*kind, bits),
                // Filled in below.
                Place::Local(_) | Place::Entry(_) => Value::Null,
            };
            self.stack.push(value);
        }
        for (slot, known) in site.locals.iter().enumerate().take(native.locals) {
            if let Slot::Is(kind) = known {
                // SAFETY: as above.
                self.locals[base + slot] = unsafe { memory.take(local(slot), *kind) };
            }
        }
        let first = self.stack.len() - site.stack.len();
        for (at, (_, place)) in site.stack.iter().enumerate() {
            match *place {
                Place::Local(slot) => {
                    self.stack[first + at] = self.locals[base + usize::from(slot)].clone();
                }
                Place::Entry(owner) => {
                    self.stack[first + at] = self.stack[first + owner as usize].clone();
                }
                _ => {}
            }
        }
        let iterators = site.locals.get(native.locals..).unwrap_or_default();
        for (index, slots) in iterators.chunks(ITER_SLOTS).enumerate() {
            let slot = native.locals + index * ITER_SLOTS;
            // SAFETY: as above. The array of a loop that is over is dropped.
            let take = |at: usize| match slots.get(at) {
                Some(Slot::Is(kind)) => unsafe { memory.take(local(slot + at), *kind) },
                _ => Value::Null,
            };
            let (next, over, start) = (take(0), take(1), take(2));
            match site.iters.get(index) {
                Some(Iter::Range) => {
                    let (next, end, start) = (next.as_int(), over.as_int(), start.as_int());
                    self.iter_stack.push(IterState {
                        index: next.wrapping_sub(start) as usize,
                        range: Some((next, end, start)),
                        ..IterState::default()
                    });
                }
                Some(Iter::Over(_)) => self.iter_stack.push(IterState {
                    items: over,
                    index: next.as_int() as usize,
                    ..IterState::default()
                }),
                None => {}
            }
        }
    }
}

/// Equal to the last bit.
fn is_same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HostEnv;
    use crate::compiler::Compiler;
    use super_core::{Diagnostics, Interner};
    use super_frontend::{Lexer, Parser, SemanticAnalyzer};

    fn chunk(src: &str, names: &mut Interner) -> Chunk {
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, names, &mut diags).tokenize();
        let module = Parser::new(&tokens, src, names, &mut diags).parse_module();
        let typed = SemanticAnalyzer::new(names, &mut diags).analyze(&module);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        Compiler::new(names, &typed, false).compile(&module)
    }

    #[test]
    fn code_is_for_one_program_and_host() {
        let mut names = Interner::new();
        let old = chunk("f(n: i64) : i64 { n * 3 }", &mut names);
        let new = chunk("f(n: i64) : i64 { n * 5 }", &mut names);
        let host = Arc::new(HostEnv::new());
        let mut vm = Vm::new(old, &names).with_host(Arc::clone(&host));
        vm.set_jit(JitOptions::EAGER);
        let call = |vm: &mut Vm| vm.call_named("f", vec![Value::Int(7)]).unwrap().as_int();
        for _ in 0..3 {
            vm.set_host(Arc::clone(&host));
            assert_eq!(call(&mut vm), 21);
        }
        // The same host again is no reason to compile again.
        assert_eq!(vm.jit_stats().compiled, usize::from(exec::SUPPORTED));
        assert_eq!(vm.jit_stats().runs, 3 * u64::from(exec::SUPPORTED));
        vm.chunk = Arc::new(new);
        assert_eq!([call(&mut vm), call(&mut vm)], [35, 35]);
        vm.set_host(Arc::new(HostEnv::new()));
        assert_eq!(vm.jit_stats().compiled, 0);
    }
}
