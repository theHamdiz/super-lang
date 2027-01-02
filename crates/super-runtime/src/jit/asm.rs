//! What the code generator needs from a processor.

use super::types::{Cond, FloatOp, IntOp};

/// A place in the code, known once it is bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label(pub u32);

/// A register that can hold a local for a whole function.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub reg: u8,
    /// Whether helper functions leave it alone.
    pub kept: bool,
}

const fn pin(reg: u8, kept: bool) -> Pin {
    Pin { reg, kept }
}

/// The kept registers first.
pub const fn pins<const N: usize>(regs: [(u8, bool); N]) -> [Pin; N] {
    let mut out = [pin(0, false); N];
    let mut i = 0;
    while i < N {
        out[i] = pin(regs[i].0, regs[i].1);
        i += 1;
    }
    out
}

/// One instruction, or a remark, in a listing.
#[derive(Clone, Debug)]
pub struct Line {
    pub at: usize,
    pub text: String,
    pub remark: bool,
}

/// Bytes with holes for distances that are not known yet, and an optional listing.
#[derive(Default)]
pub struct Code {
    pub bytes: Vec<u8>,
    labels: Vec<Option<usize>>,
    /// Where a distance to a label goes. How is up to the processor.
    fixups: Vec<(usize, Label, u8)>,
    pub listing: Option<Vec<Line>>,
}

impl Code {
    /// Empty code that also keeps every instruction as text.
    pub fn listed() -> Self {
        Self {
            listing: Some(Vec::new()),
            ..Self::default()
        }
    }

    pub fn label(&mut self) -> Label {
        self.labels.push(None);
        Label(self.labels.len() as u32 - 1)
    }

    pub fn bind(&mut self, label: Label) {
        self.labels[label.0 as usize] = Some(self.bytes.len());
        self.remark(|| format!("L{}:", label.0));
    }

    /// The distance to `label` belongs at the current end.
    pub fn fixup(&mut self, label: Label, how: u8) {
        self.fixups.push((self.bytes.len(), label, how));
    }

    /// Every hole with the position it refers to.
    pub fn holes(&mut self) -> Vec<(usize, usize, u8)> {
        let fixups = std::mem::take(&mut self.fixups);
        let target = |label: Label| self.offset(label);
        fixups
            .into_iter()
            .map(|(at, label, how)| (at, target(label), how))
            .collect()
    }

    pub fn offset(&self, label: Label) -> usize {
        self.labels[label.0 as usize].expect("every label that is used is bound")
    }

    pub fn text(&mut self, at: usize, text: impl FnOnce() -> String) {
        if let Some(lines) = &mut self.listing {
            lines.push(Line {
                at,
                text: text(),
                remark: false,
            });
        }
    }

    pub fn remark(&mut self, text: impl FnOnce() -> String) {
        if let Some(lines) = &mut self.listing {
            lines.push(Line {
                at: self.bytes.len(),
                text: text(),
                remark: true,
            });
        }
    }
}

/// Emits instructions. Registers are given by number, integer and float registers apart. The
/// register `S0` is for the code generator to use between two calls; an assembler may
/// use others that are in none of the lists.
///
/// Offsets are in bytes from the frame, or from the [context](super::exec::Context) for the
/// methods named `ctx`.
pub trait Asm {
    /// Registers for values on the stack. None of them is an argument register that is written
    /// before all of them have been read.
    const TEMPS: &'static [u8];
    const FLOAT_TEMPS: &'static [u8];
    const PINS: &'static [Pin];
    const FLOAT_PINS: &'static [Pin];
    const S0: u8;
    /// Arguments and result of helpers. Functions return integers in `RESULT` as well.
    const ARGS: [u8; 3];
    const RESULT: u8;
    const FLOAT_RESULT: u8;

    fn new(code: Code) -> Self;
    fn code(&mut self) -> &mut Code;
    /// Fill in the distances. False when one is too far for this processor.
    fn link(&mut self) -> bool;

    fn mov(&mut self, to: u8, from: u8);
    fn imm(&mut self, to: u8, value: i64);
    fn fmov(&mut self, to: u8, from: u8);
    fn float_from_bits(&mut self, to: u8, from: u8);
    fn float_to_bits(&mut self, to: u8, from: u8);

    fn load(&mut self, to: u8, off: u32);
    fn store(&mut self, from: u8, off: u32);
    fn fload(&mut self, to: u8, off: u32);
    fn fstore(&mut self, from: u8, off: u32);
    fn address(&mut self, to: u8, off: u32);
    fn ctx_store(&mut self, from: u8, off: u32);
    fn ctx_load(&mut self, to: u8, off: u32);
    fn ctx_add(&mut self, off: u32, n: i32);
    /// Count the word at `off` down, or go to `empty` if it is zero.
    fn ctx_take(&mut self, off: u32, empty: Label);

    fn int(&mut self, op: IntOp, to: u8, a: u8, b: u8);
    fn int_imm(&mut self, op: IntOp, to: u8, a: u8, imm: i64);
    /// `b` is not zero.
    fn divide(&mut self, rem: bool, to: u8, a: u8, b: u8);
    fn divide_imm(&mut self, rem: bool, to: u8, a: u8, by: i64);
    fn neg(&mut self, to: u8, a: u8);
    fn not(&mut self, to: u8, a: u8);
    fn abs(&mut self, to: u8, a: u8);
    /// One less, but not below zero.
    fn predecessor(&mut self, to: u8, a: u8);

    fn cmp(&mut self, a: u8, b: u8);
    fn cmp_imm(&mut self, a: u8, b: i64);
    /// After `cmp`, signed.
    fn jump_if(&mut self, cond: Cond, to: Label);
    fn set_if(&mut self, cond: Cond, to: u8);
    /// After `cmp`, unsigned `a >= b`.
    fn jump_not_below(&mut self, to: Label);
    fn jump_zero(&mut self, a: u8, zero: bool, to: Label);
    fn jump(&mut self, to: Label);

    fn float(&mut self, op: FloatOp, to: u8, a: u8, b: u8);
    fn fneg(&mut self, to: u8, a: u8);
    fn fabs(&mut self, to: u8, a: u8);
    fn fsqrt(&mut self, to: u8, a: u8);
    /// Jump if `a cond b` is `when`. No ordering holds with a NaN.
    fn jump_float(&mut self, cond: Cond, a: u8, b: u8, when: bool, to: Label);
    fn set_float(&mut self, cond: Cond, to: u8, a: u8, b: u8);
    fn to_float(&mut self, to: u8, a: u8);
    /// Convert like `as i64`, or go to `slow` for numbers that the instruction cannot handle.
    /// Then `to` has been written, but no other register.
    fn to_int(&mut self, to: u8, a: u8, slow: Label);

    /// The word at `base + 8 * index`.
    fn element(&mut self, to: u8, base: u8, index: u8);
    fn set_element(&mut self, from: u8, base: u8, index: u8);
    fn felement(&mut self, to: u8, base: u8, index: u8);
    fn set_felement(&mut self, from: u8, base: u8, index: u8);

    fn call_helper(&mut self, address: usize);
    fn call(&mut self, to: Label);
    fn call_address(&mut self, address: usize);
    /// Move the frame by `bytes`.
    fn shift_frame(&mut self, bytes: i32);
    /// First and last instructions of a function.
    fn enter(&mut self);
    fn leave(&mut self, returned: bool);
    /// After a call: go to `to` if the callee gave up.
    fn jump_gave_up(&mut self, to: Label);
    /// Note the site in `S0` and leave without having returned.
    fn unwind(&mut self);
    /// `fn(entry, frame, context) -> status` in the C calling convention of the helpers.
    fn trampoline(&mut self);
}
