//! Which locals of a function may still be read, before each of its instructions.

use crate::bytecode::{Chunk, FunctionChunk, Op};
use std::ops::Range;

pub(super) struct Live {
    start: usize,
    /// Words of 64 locals for each instruction.
    words: usize,
    bits: Vec<u64>,
}

impl Live {
    pub fn of(chunk: &Chunk, function: &FunctionChunk, code: Range<usize>) -> Self {
        let words = usize::from(function.local_count).div_ceil(64).max(1);
        let mut out = Self {
            start: code.start,
            words,
            bits: vec![0; words * code.len()],
        };
        let set = |row: &mut [u64], slot: u16| {
            if let Some(word) = row.get_mut(usize::from(slot) / 64) {
                *word |= 1 << (slot % 64);
            }
        };
        let clear = |row: &mut [u64], slot: u16| {
            if let Some(word) = row.get_mut(usize::from(slot) / 64) {
                *word &= !(1 << (slot % 64));
            }
        };
        let mut changed = true;
        while changed {
            changed = false;
            for at in code.clone().rev() {
                let op = &chunk.ops[at];
                let mut row = vec![0; words];
                let falls = !matches!(op, Op::Jump(_) | Op::Return | Op::Halt);
                let next = [
                    falls.then_some(at + 1),
                    op.jump_target().map(|t| t as usize),
                ];
                for next in next.into_iter().flatten().filter(|n| code.contains(n)) {
                    for (word, more) in row.iter_mut().zip(out.row(next)) {
                        *word |= more;
                    }
                }
                match op {
                    Op::StoreLocal(slot) | Op::Release(slot) => clear(&mut row, *slot),
                    Op::LoadLocal(slot) => set(&mut row, *slot),
                    Op::Move(dst, src) => {
                        clear(&mut row, *dst);
                        set(&mut row, *src);
                    }
                    Op::LoopStep { counter, limit, .. } => {
                        set(&mut row, *counter);
                        set(&mut row, *limit);
                    }
                    // The caller takes `@` parameters back.
                    Op::Return => {
                        for (slot, _) in function.mut_params.iter().enumerate().filter(|p| *p.1) {
                            set(&mut row, slot as u16);
                        }
                    }
                    _ => {}
                }
                let place = (at - code.start) * words;
                let old = &mut out.bits[place..place + words];
                if *old != row[..] {
                    old.copy_from_slice(&row);
                    changed = true;
                }
            }
        }
        out
    }

    fn row(&self, at: usize) -> &[u64] {
        let place = (at - self.start) * self.words;
        &self.bits[place..place + self.words]
    }

    /// A slot beyond the declared ones counts as live.
    pub fn at(&self, at: usize, slot: usize) -> bool {
        self.row(at)
            .get(slot / 64)
            .is_none_or(|word| word >> (slot % 64) & 1 == 1)
    }
}
