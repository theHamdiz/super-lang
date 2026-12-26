//! Control flow and operand-stack shape of one bytecode body.

use crate::bytecode::{Chunk, Op};
use std::collections::BTreeMap;

/// Ops that need the VM's scheduler; C code stops when it reaches one.
pub(super) fn is_unsupported(op: &Op) -> bool {
    matches!(
        op,
        Op::ChanNew
            | Op::ChanSend
            | Op::ChanRecv
            | Op::ChanClose
            | Op::ChanTryRecv
            | Op::ChanTrySend
            | Op::SharedNew
            | Op::SharedLoad
            | Op::SharedAdd
            | Op::SelectWhen(_)
    )
}

/// Where top-level code starts: function bodies come first, behind a jump over them.
pub(super) fn module_start(chunk: &Chunk) -> usize {
    match chunk.ops.first() {
        Some(Op::Jump(t)) => (*t as usize).min(chunk.ops.len()),
        _ => 0,
    }
}

/// `return` in a `test` block ends only that test: entry of the next one after `pc`.
pub(super) fn next_test(chunk: &Chunk, pc: usize) -> Option<usize> {
    let entries = chunk.tests.iter().map(|t| t.entry as usize);
    entries.filter(|entry| *entry > pc).min()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    /// Operand-stack depth before the op.
    pub stack: usize,
    /// Open `for` loops before the op.
    pub iters: usize,
}

/// Reachable ops of one function (or of top-level code), with their stack shape.
pub(super) struct Flow {
    pub entry: usize,
    pub top_level: bool,
    pub ops: BTreeMap<usize, Shape>,
    pub max_stack: usize,
    pub max_iters: usize,
}

impl Flow {
    pub fn of_function(chunk: &Chunk, fi: usize) -> Result<Self, String> {
        Self::explore(chunk, chunk.functions[fi].entry as usize, false)
    }

    pub fn of_top_level(chunk: &Chunk) -> Result<Self, String> {
        Self::explore(chunk, module_start(chunk), true)
    }

    fn explore(chunk: &Chunk, entry: usize, top_level: bool) -> Result<Self, String> {
        let mut flow = Self {
            entry,
            top_level,
            ops: BTreeMap::new(),
            max_stack: 0,
            max_iters: 0,
        };
        let mut todo = vec![(entry, Shape { stack: 0, iters: 0 })];
        while let Some((pc, shape)) = todo.pop() {
            let Some(op) = chunk.ops.get(pc) else {
                continue;
            };
            if let Some(seen) = flow.ops.get(&pc) {
                if *seen != shape {
                    return Err(format!(
                        "op {pc} ({op:?}) is reached with {seen:?} and {shape:?}"
                    ));
                }
                continue;
            }
            flow.ops.insert(pc, shape);
            let after = flow.shape_after(op, shape);
            flow.max_stack = flow.max_stack.max(shape.stack.max(after.stack));
            flow.max_iters = flow.max_iters.max(after.iters);
            for next in flow.successors(chunk, pc) {
                let shape = match op {
                    Op::Return => Shape { stack: 0, iters: 0 },
                    Op::IterNext(done) if next == *done as usize && next != pc + 1 => Shape {
                        iters: after.iters.saturating_sub(1),
                        ..after
                    },
                    _ => after,
                };
                todo.push((next, shape));
            }
        }
        Ok(flow)
    }

    fn shape_after(&self, op: &Op, before: Shape) -> Shape {
        let (pops, pushes) = op.stack_effect();
        Shape {
            stack: before.stack.saturating_sub(pops) + pushes,
            iters: match op {
                Op::IterBegin => before.iters + 1,
                Op::IterPop => before.iters.saturating_sub(1),
                _ => before.iters,
            },
        }
    }

    pub fn successors(&self, chunk: &Chunk, pc: usize) -> Vec<usize> {
        let op = &chunk.ops[pc];
        match op {
            Op::Jump(t) => vec![*t as usize],
            Op::JumpIfFalse(t)
            | Op::JumpIfTrue(t)
            | Op::JumpIfLt(t)
            | Op::JumpIfGe(t)
            | Op::JumpIfEq(t)
            | Op::JumpIfNe(t)
            | Op::IterNext(t) => vec![pc + 1, *t as usize],
            Op::LoopStep { body, .. } => vec![pc + 1, *body as usize],
            Op::Return if self.top_level => next_test(chunk, pc).into_iter().collect(),
            Op::Return | Op::Halt | Op::Panic => Vec::new(),
            op if is_unsupported(op) => Vec::new(),
            _ => vec![pc + 1],
        }
    }
}
