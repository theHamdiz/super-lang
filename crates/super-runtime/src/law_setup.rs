//! Which top-level names of a module have the same value in every run.
//!
//! A law is about all runs of a program. If the setup of its module asks the clock, what it
//! makes of the answer is not a constant, but everything else still is. This follows the
//! setup as it runs, and errs on the side of "not a constant".

use crate::bytecode::{Chunk, Op};
use crate::law_sym::end_of;
use crate::moves::places_of;
use crate::places::Root;
use crate::value::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use super_core::SymId;

#[derive(Debug, Default)]
pub(crate) struct Setup {
    /// The statement that runs has used something that differs between runs.
    pub(crate) dirty: AtomicBool,
    /// What the setup did cannot be told apart by statement any more.
    lost: bool,
    /// Everything that a call can store is in `varying`.
    wide: bool,
    varying: HashSet<SymId>,
}

/// What of the state of the VM matters here.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    /// Outside of every function.
    pub(crate) top: bool,
    /// Outside of every expression and loop, too.
    pub(crate) between: bool,
}

impl Setup {
    /// Before `op` runs.
    pub(crate) fn step(&mut self, op: &Op, at: At, chunk: &Chunk) {
        if at.between && !self.lost {
            *self.dirty.get_mut() = false;
        }
        if read_by(op, chunk).is_some_and(|name| self.varying.contains(&name)) {
            *self.dirty.get_mut() = true;
        }
        // Tasks run in any order.
        if matches!(
            op,
            Op::Spawn(_) | Op::Await | Op::ParEachBegin(_) | Op::SelectWhen(_)
        ) {
            self.lose();
            self.varying.extend(stored(chunk).map(|(_, name)| name));
        }
        if !*self.dirty.get_mut() {
            return;
        }
        let write = match op {
            Op::StoreGlobal(name) => Some(*name),
            op => place_of(op, chunk),
        };
        self.varying.extend(write);
        let branches = !matches!(op, Op::Jump(_)) && op.jump_target().is_some();
        // Later statements can read this local, or run or not.
        if at.top && (branches || matches!(op, Op::StoreLocal(_) | Op::Move(..))) {
            self.lose();
        }
        // Another run may go another way, and store something else there.
        let calls = matches!(op, Op::CallValue(_) | Op::CallHost(..));
        if (branches || calls) && !self.wide {
            self.wide = true;
            self.varying.extend(assigned_again(chunk));
        }
    }

    fn lose(&mut self) {
        self.lost = true;
        *self.dirty.get_mut() = true;
    }

    /// The names whose value is not a constant.
    pub(crate) fn varying(&self, globals: &HashMap<SymId, Value>) -> HashSet<SymId> {
        let mut all = self.varying.clone();
        // Someone else may hold these, and change them.
        if self.lost || !all.is_empty() || self.dirty.load(Ordering::Relaxed) {
            let shared = globals.iter().filter(|(_, v)| is_shared(v));
            all.extend(shared.map(|(name, _)| *name));
        }
        all
    }
}

fn place_of(op: &Op, chunk: &Chunk) -> Option<SymId> {
    match places_of(chunk, op).map(|p| p.root) {
        Some(Root::Global(name)) => Some(name),
        _ => None,
    }
}

/// The top-level name that `op` reads.
pub(crate) fn read_by(op: &Op, chunk: &Chunk) -> Option<SymId> {
    match op {
        Op::LoadGlobal(name) | Op::TakeGlobal(name) | Op::TakeGlobalField(name, _) => Some(*name),
        op => place_of(op, chunk),
    }
}

fn stored(chunk: &Chunk) -> impl Iterator<Item = (usize, SymId)> + '_ {
    let ops = chunk.ops.iter().enumerate();
    ops.filter_map(|(at, op)| match op {
        Op::StoreGlobal(name) => Some((at, *name)),
        op => match places_of(chunk, op).map(|p| p.root) {
            Some(Root::Global(name)) => Some((at, name)),
            _ => None,
        },
    })
}

/// The names that are assigned inside of a function, or in more than one place.
fn assigned_again(chunk: &Chunk) -> Vec<SymId> {
    // The program begins by jumping over its functions.
    let top = match chunk.ops.first() {
        Some(Op::Jump(to)) => *to as usize,
        _ => chunk.ops.len(),
    };
    let entries = chunk.functions.iter().map(|f| f.entry as usize);
    let after = entries.filter(|entry| (top..chunk.ops.len()).contains(entry));
    let after: Vec<_> = after.map(|entry| entry..end_of(chunk, entry)).collect();
    let mut seen = HashSet::new();
    stored(chunk)
        .filter(|(at, name)| {
            let inside = *at < top || after.iter().any(|body| body.contains(at));
            !seen.insert(*name) || inside
        })
        .map(|(_, name)| name)
        .collect()
}

fn is_shared(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_) => false,
        Value::Bytes(_) | Value::Range { .. } | Value::ArrayI64(_) | Value::ArrayF64(_) => false,
        Value::Array(items) => items.iter().any(is_shared),
        Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
            fields.values().any(is_shared)
        }
        _ => true,
    }
}
