//! x86-64.
//!
//! `rbx` is the frame, `r15` the context; `rax`, `rcx`, `rdx`, `xmm0` and `xmm1` are scratch.
//! Helpers use the System V convention, on Windows as well: the compiler that calls the
//! trampoline then saves what that convention does not.

use super::asm::{Asm, Code, Label, Pin, pins};
use super::exec::ctx;
use super::types::{Cond, FloatOp, IntOp};

const RAX: u8 = 0;
const RCX: u8 = 1;
const RDX: u8 = 2;
const RBX: u8 = 3;
const RSP: u8 = 4;
const RBP: u8 = 5;
const RSI: u8 = 6;
const RDI: u8 = 7;
const R12: u8 = 12;
const R13: u8 = 13;
const R14: u8 = 14;
const R15: u8 = 15;

const FRAME: u8 = RBX;
const CTX: u8 = R15;

const NAMES: [&str; 16] = [
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];

/// The lowest byte of a register.
const BYTE_NAMES: [&str; 16] = [
    "al", "cl", "dl", "bl", "spl", "bpl", "sil", "dil", "r8b", "r9b", "r10b", "r11b", "r12b",
    "r13b", "r14b", "r15b",
];

fn name(r: u8) -> &'static str {
    NAMES[usize::from(r)]
}

pub struct X64(Code);

/// Condition codes, as in `jcc` and `setcc`.
fn cc(cond: Cond) -> u8 {
    match cond {
        Cond::Eq => 0x4,
        Cond::Ne => 0x5,
        Cond::Lt => 0xC,
        Cond::Ge => 0xD,
        Cond::Le => 0xE,
        Cond::Gt => 0xF,
    }
}

const ABOVE_EQUAL: u8 = 0x3;
const ABOVE: u8 = 0x7;
const BELOW: u8 = 0x2;
const PARITY: u8 = 0xA;
const NO_PARITY: u8 = 0xB;

fn cc_name(code: u8) -> &'static str {
    [
        "o", "no", "b", "ae", "e", "ne", "be", "a", "s", "ns", "p", "np", "l", "ge", "le", "g",
    ][usize::from(code)]
}

impl X64 {
    fn put(&mut self, bytes: &[u8]) {
        self.0.bytes.extend_from_slice(bytes);
    }

    /// `[prefix] [rex] opcode modrm` with two registers. `w` asks for 64 bits.
    fn rr(&mut self, prefix: &[u8], w: bool, op: &[u8], reg: u8, rm: u8) {
        self.put(prefix);
        self.rex(w, reg, 0, rm, false);
        self.put(op);
        self.put(&[0xC0 | (reg & 7) << 3 | (rm & 7)]);
    }

    /// The same for 8-bit registers, where `rsi` and `rdi` need the prefix to be meant.
    fn rr8(&mut self, op: &[u8], reg: u8, rm: u8) {
        self.rex(false, reg, 0, rm, rm >= 4 || reg >= 4);
        self.put(op);
        self.put(&[0xC0 | (reg & 7) << 3 | (rm & 7)]);
    }

    fn rex(&mut self, w: bool, reg: u8, index: u8, base: u8, force: bool) {
        let bits = u8::from(w) << 3 | (reg >> 3 & 1) << 2 | (index >> 3 & 1) << 1 | (base >> 3 & 1);
        if bits != 0 || force {
            self.put(&[0x40 | bits]);
        }
    }

    /// With the memory operand `[base + off]`. `base` is not `rsp` or `r12`.
    fn rm(&mut self, prefix: &[u8], w: bool, op: &[u8], reg: u8, base: u8, off: i32) {
        self.put(prefix);
        self.rex(w, reg, 0, base, false);
        self.put(op);
        let reg = (reg & 7) << 3;
        match i8::try_from(off) {
            Ok(0) if base & 7 != RBP => self.put(&[reg | (base & 7)]),
            Ok(off) => self.put(&[0x40 | reg | (base & 7), off as u8]),
            Err(_) => {
                self.put(&[0x80 | reg | (base & 7)]);
                self.put(&off.to_le_bytes());
            }
        }
    }

    /// With the memory operand `[base + 8 * index]`. `base` is not `rbp` or `r13`.
    fn rx(&mut self, prefix: &[u8], w: bool, op: &[u8], reg: u8, base: u8, index: u8) {
        self.put(prefix);
        self.rex(w, reg, index, base, false);
        self.put(op);
        self.put(&[
            (reg & 7) << 3 | 0b100,
            0b11 << 6 | (index & 7) << 3 | (base & 7),
        ]);
    }

    fn note(&mut self, at: usize, text: impl FnOnce() -> String) {
        self.0.text(at, text);
    }

    fn here(&self) -> usize {
        self.0.bytes.len()
    }

    fn mem(base: u8, off: u32) -> String {
        format!("[{}+{off:#x}]", name(base))
    }

    fn load_from(&mut self, to: u8, base: u8, off: u32) {
        let at = self.here();
        self.rm(&[], true, &[0x8B], to, base, off as i32);
        self.note(at, || format!("mov {}, {}", name(to), Self::mem(base, off)));
    }

    fn store_to(&mut self, from: u8, base: u8, off: u32) {
        let at = self.here();
        self.rm(&[], true, &[0x89], from, base, off as i32);
        self.note(at, || {
            format!("mov {}, {}", Self::mem(base, off), name(from))
        });
    }

    fn fstore_to(&mut self, from: u8, base: u8, off: u32) {
        let at = self.here();
        self.rm(&[0xF2], false, &[0x0F, 0x11], from, base, off as i32);
        self.note(at, || format!("movsd {}, xmm{from}", Self::mem(base, off)));
    }

    /// `op to, from` for the plain two-operand instructions.
    fn alu(&mut self, op: u8, text: &str, to: u8, from: u8) {
        let at = self.here();
        self.rr(&[], true, &[op], from, to);
        self.note(at, || format!("{text} {}, {}", name(to), name(from)));
    }

    /// `op to, imm`, where `digit` selects the operation.
    fn alu_imm(&mut self, digit: u8, text: &str, to: u8, imm: i32) {
        let at = self.here();
        match i8::try_from(imm) {
            Ok(imm) => {
                self.rr(&[], true, &[0x83], digit, to);
                self.put(&[imm as u8]);
            }
            Err(_) => {
                self.rr(&[], true, &[0x81], digit, to);
                self.put(&imm.to_le_bytes());
            }
        }
        self.note(at, || format!("{text} {}, {imm}", name(to)));
    }

    /// The one-operand group `F7`.
    fn unary(&mut self, digit: u8, text: &str, to: u8) {
        let at = self.here();
        self.rr(&[], true, &[0xF7], digit, to);
        self.note(at, || format!("{text} {}", name(to)));
    }

    /// Shift by `rcx` or by a constant.
    fn shift(&mut self, op: IntOp, to: u8, by: Option<u8>) {
        let (digit, text) = match op {
            IntOp::Shl => (4, "shl"),
            IntOp::Shr => (7, "sar"),
            _ => (5, "shr"),
        };
        let at = self.here();
        match by {
            Some(n) => {
                self.rr(&[], true, &[0xC1], digit, to);
                self.put(&[n]);
                self.note(at, || format!("{text} {}, {n}", name(to)));
            }
            None => {
                self.rr(&[], true, &[0xD3], digit, to);
                self.note(at, || format!("{text} {}, cl", name(to)));
            }
        }
    }

    fn imul(&mut self, to: u8, from: u8) {
        let at = self.here();
        self.rr(&[], true, &[0x0F, 0xAF], to, from);
        self.note(at, || format!("imul {}, {}", name(to), name(from)));
    }

    fn jcc(&mut self, code: u8, to: Label) {
        let at = self.here();
        self.put(&[0x0F, 0x80 | code]);
        self.0.fixup(to, 0);
        self.put(&[0; 4]);
        self.note(at, || format!("j{} L{}", cc_name(code), to.0));
    }

    fn setcc(&mut self, code: u8, to: u8) {
        let at = self.here();
        self.rr8(&[0x0F, 0x90 | code], 0, to);
        self.note(at, || {
            format!("set{} {}", cc_name(code), BYTE_NAMES[usize::from(to)])
        });
        let at = self.here();
        self.rr8(&[0x0F, 0xB6], to, to);
        self.note(at, || {
            format!("movzx {}, {}", name(to), BYTE_NAMES[usize::from(to)])
        });
    }

    fn sse(&mut self, prefix: u8, op: u8, text: &str, to: u8, from: u8) {
        let at = self.here();
        self.rr(&[prefix], false, &[0x0F, op], to, from);
        self.note(at, || format!("{text} xmm{to}, xmm{from}"));
    }

    /// Compare so that `ja` and `jae` answer `cond`, which they deny for a NaN; or, for equality,
    /// so that `ZF` without `PF` does.
    fn float_flags(&mut self, cond: Cond, a: u8, b: u8) -> u8 {
        let (a, b, code) = match cond {
            Cond::Gt => (a, b, ABOVE),
            Cond::Ge => (a, b, ABOVE_EQUAL),
            Cond::Lt => (b, a, ABOVE),
            Cond::Le => (b, a, ABOVE_EQUAL),
            Cond::Eq | Cond::Ne => (a, b, cc(cond)),
        };
        self.sse(0x66, 0x2E, "ucomisd", a, b);
        code
    }

    fn push(&mut self, r: u8) {
        let at = self.here();
        self.rex(false, 0, 0, r, false);
        self.put(&[0x50 | (r & 7)]);
        self.note(at, || format!("push {}", name(r)));
    }

    fn pop(&mut self, r: u8) {
        let at = self.here();
        self.rex(false, 0, 0, r, false);
        self.put(&[0x58 | (r & 7)]);
        self.note(at, || format!("pop {}", name(r)));
    }

    fn call_reg(&mut self, r: u8) {
        let at = self.here();
        self.rr(&[], false, &[0xFF], 2, r);
        self.note(at, || format!("call {}", name(r)));
    }

    fn ret(&mut self) {
        let at = self.here();
        self.put(&[0xC3]);
        self.note(at, || "ret".into());
    }

    fn zero(&mut self, r: u8) {
        let at = self.here();
        self.rr(&[], false, &[0x31], r, r);
        self.note(at, || format!("xor {0}, {0}", name(r)));
    }

    /// Mask with one bit, `sign`, set or clear, applied by `op`.
    fn float_sign(&mut self, to: u8, a: u8, mask: i64, op: u8, text: &str) {
        self.imm(RAX, mask);
        self.float_from_bits(1, RAX);
        self.fmov(to, a);
        self.sse(0x66, op, text, to, 1);
    }
}

/// What the trampoline saves, in order.
const SAVED: [u8; 6] = [RBX, RBP, R12, R13, R14, R15];

impl Asm for X64 {
    const TEMPS: &'static [u8] = &[RSI, RDI, 8, 9];
    const FLOAT_TEMPS: &'static [u8] = &[2, 3, 4, 5, 6, 7];
    const PINS: &'static [Pin] = &pins([
        (R12, true),
        (R13, true),
        (R14, true),
        (RBP, true),
        (10, false),
        (11, false),
    ]);
    const FLOAT_PINS: &'static [Pin] = &pins([
        (8, false),
        (9, false),
        (10, false),
        (11, false),
        (12, false),
        (13, false),
        (14, false),
        (15, false),
    ]);
    const S0: u8 = RAX;
    const ARGS: [u8; 3] = [RDI, RSI, RDX];
    const RESULT: u8 = RAX;
    const FLOAT_RESULT: u8 = 0;

    fn new(code: Code) -> Self {
        Self(code)
    }

    fn code(&mut self) -> &mut Code {
        &mut self.0
    }

    fn link(&mut self) -> bool {
        for (at, target, _) in self.0.holes() {
            let distance = target as i64 - (at as i64 + 4);
            let Ok(distance) = i32::try_from(distance) else {
                return false;
            };
            self.0.bytes[at..at + 4].copy_from_slice(&distance.to_le_bytes());
        }
        true
    }

    fn mov(&mut self, to: u8, from: u8) {
        if to != from {
            self.alu(0x89, "mov", to, from);
        }
    }

    fn imm(&mut self, to: u8, value: i64) {
        let at = self.here();
        if value == 0 {
            return self.zero(to);
        }
        if let Ok(value) = u32::try_from(value) {
            self.rex(false, 0, 0, to, false);
            self.put(&[0xB8 | (to & 7)]);
            self.put(&value.to_le_bytes());
        } else if let Ok(value) = i32::try_from(value) {
            self.rr(&[], true, &[0xC7], 0, to);
            self.put(&value.to_le_bytes());
        } else {
            self.rex(true, 0, 0, to, false);
            self.put(&[0xB8 | (to & 7)]);
            self.put(&value.to_le_bytes());
        }
        self.note(at, || format!("mov {}, {value:#x}", name(to)));
    }

    fn fmov(&mut self, to: u8, from: u8) {
        if to != from {
            let at = self.here();
            self.rr(&[], false, &[0x0F, 0x28], to, from);
            self.note(at, || format!("movaps xmm{to}, xmm{from}"));
        }
    }

    fn float_from_bits(&mut self, to: u8, from: u8) {
        let at = self.here();
        self.rr(&[0x66], true, &[0x0F, 0x6E], to, from);
        self.note(at, || format!("movq xmm{to}, {}", name(from)));
    }

    fn float_to_bits(&mut self, to: u8, from: u8) {
        let at = self.here();
        self.rr(&[0x66], true, &[0x0F, 0x7E], from, to);
        self.note(at, || format!("movq {}, xmm{from}", name(to)));
    }

    fn load(&mut self, to: u8, off: u32) {
        self.load_from(to, FRAME, off);
    }

    fn store(&mut self, from: u8, off: u32) {
        self.store_to(from, FRAME, off);
    }

    fn fload(&mut self, to: u8, off: u32) {
        let at = self.here();
        self.rm(&[0xF2], false, &[0x0F, 0x10], to, FRAME, off as i32);
        self.note(at, || format!("movsd xmm{to}, {}", Self::mem(FRAME, off)));
    }

    fn fstore(&mut self, from: u8, off: u32) {
        self.fstore_to(from, FRAME, off);
    }

    fn address(&mut self, to: u8, off: u32) {
        let at = self.here();
        self.rm(&[], true, &[0x8D], to, FRAME, off as i32);
        self.note(at, || {
            format!("lea {}, {}", name(to), Self::mem(FRAME, off))
        });
    }

    fn ctx_store(&mut self, from: u8, off: u32) {
        self.store_to(from, CTX, off);
    }

    fn ctx_load(&mut self, to: u8, off: u32) {
        self.load_from(to, CTX, off);
    }

    fn ctx_add(&mut self, off: u32, n: i32) {
        let at = self.here();
        self.rm(&[], true, &[0x81], 0, CTX, off as i32);
        self.put(&n.to_le_bytes());
        self.note(at, || format!("add qword {}, {n}", Self::mem(CTX, off)));
    }

    fn ctx_take(&mut self, off: u32, empty: Label) {
        let at = self.here();
        self.rm(&[], true, &[0x83], 5, CTX, off as i32);
        self.put(&[1]);
        self.note(at, || format!("sub qword {}, 1", Self::mem(CTX, off)));
        self.jcc(BELOW, empty);
    }

    fn int(&mut self, op: IntOp, to: u8, a: u8, b: u8) {
        let (code, text, commutes) = match op {
            IntOp::Add => (0x01, "add", true),
            IntOp::Sub => (0x29, "sub", false),
            IntOp::And => (0x21, "and", true),
            IntOp::Or => (0x09, "or", true),
            IntOp::Xor => (0x31, "xor", true),
            IntOp::Mul => (0, "", true),
            IntOp::Shl | IntOp::Shr | IntOp::UShr => {
                // The processor itself looks only at the low six bits.
                self.mov(RCX, b);
                self.mov(to, a);
                return self.shift(op, to, None);
            }
        };
        let (a, b) = if to == b && commutes { (b, a) } else { (a, b) };
        let b = if to == b && to != a {
            self.mov(RAX, b);
            RAX
        } else {
            b
        };
        self.mov(to, a);
        if op == IntOp::Mul {
            self.imul(to, b);
        } else {
            self.alu(code, text, to, b);
        }
    }

    fn int_imm(&mut self, op: IntOp, to: u8, a: u8, imm: i64) {
        if matches!(op, IntOp::Shl | IntOp::Shr | IntOp::UShr) {
            self.mov(to, a);
            return self.shift(op, to, Some((imm & 63) as u8));
        }
        if op == IntOp::Mul && imm > 0 && imm & (imm - 1) == 0 {
            self.mov(to, a);
            return self.shift(IntOp::Shl, to, Some(imm.trailing_zeros() as u8));
        }
        let Ok(small) = i32::try_from(imm) else {
            self.imm(RAX, imm);
            return self.int(op, to, a, RAX);
        };
        let (digit, text) = match op {
            IntOp::Add => (0, "add"),
            IntOp::Sub => (5, "sub"),
            IntOp::And => (4, "and"),
            IntOp::Or => (1, "or"),
            IntOp::Xor => (6, "xor"),
            _ => {
                let at = self.here();
                self.rr(&[], true, &[0x69], to, a);
                self.put(&small.to_le_bytes());
                return self.note(at, || format!("imul {}, {}, {small}", name(to), name(a)));
            }
        };
        // `lea` adds without moving first.
        if op == IntOp::Add && to != a && a & 7 != RSP {
            let at = self.here();
            self.rm(&[], true, &[0x8D], to, a, small);
            return self.note(at, || format!("lea {}, [{}{small:+}]", name(to), name(a)));
        }
        self.mov(to, a);
        self.alu_imm(digit, text, to, small);
    }

    fn divide(&mut self, rem: bool, to: u8, a: u8, b: u8) {
        let (wraps, done) = (self.0.label(), self.0.label());
        self.mov(RCX, b);
        // `i64::MIN / -1` stops the processor. It wraps like the negation.
        self.cmp_imm(RCX, -1);
        self.mov(RAX, a);
        self.jcc(cc(Cond::Eq), wraps);
        let at = self.here();
        self.put(&[0x48, 0x99]);
        self.note(at, || "cqo".into());
        self.unary(7, "idiv", RCX);
        if rem {
            self.mov(RAX, RDX);
        }
        self.jump(done);
        self.0.bind(wraps);
        if rem {
            self.zero(RAX);
        } else {
            self.unary(3, "neg", RAX);
        }
        self.0.bind(done);
        self.mov(to, RAX);
    }

    fn divide_imm(&mut self, rem: bool, to: u8, a: u8, by: i64) {
        if by > 1 && by & (by - 1) == 0 {
            // Round towards zero: a negative number first gets `by - 1` added.
            let bits = by.trailing_zeros() as u8;
            self.mov(RAX, a);
            self.shift(IntOp::Shr, RAX, Some(63));
            self.shift(IntOp::UShr, RAX, Some(64 - bits));
            self.alu(0x01, "add", RAX, a);
            if rem {
                // What is left after taking away the multiple.
                self.shift(IntOp::Shr, RAX, Some(bits));
                self.shift(IntOp::Shl, RAX, Some(bits));
                self.mov(RCX, a);
                self.alu(0x29, "sub", RCX, RAX);
                self.mov(to, RCX);
            } else {
                self.shift(IntOp::Shr, RAX, Some(bits));
                self.mov(to, RAX);
            }
            return;
        }
        self.imm(RCX, by);
        if by == -1 {
            return self.divide(rem, to, a, RCX);
        }
        self.mov(RAX, a);
        let at = self.here();
        self.put(&[0x48, 0x99]);
        self.note(at, || "cqo".into());
        self.unary(7, "idiv", RCX);
        self.mov(to, if rem { RDX } else { RAX });
    }

    fn neg(&mut self, to: u8, a: u8) {
        self.mov(to, a);
        self.unary(3, "neg", to);
    }

    fn not(&mut self, to: u8, a: u8) {
        self.mov(to, a);
        self.unary(2, "not", to);
    }

    fn abs(&mut self, to: u8, a: u8) {
        // With the sign in every bit of `rax`, `(a ^ rax) - rax` negates only negative numbers.
        self.mov(RAX, a);
        self.shift(IntOp::Shr, RAX, Some(63));
        self.mov(to, a);
        self.alu(0x31, "xor", to, RAX);
        self.alu(0x29, "sub", to, RAX);
    }

    fn predecessor(&mut self, to: u8, a: u8) {
        self.mov(to, a);
        // The borrow of `a < 1` cancels the subtraction.
        self.alu_imm(7, "cmp", to, 1);
        self.alu_imm(2, "adc", to, -1);
    }

    fn cmp(&mut self, a: u8, b: u8) {
        self.alu(0x39, "cmp", a, b);
    }

    fn cmp_imm(&mut self, a: u8, b: i64) {
        match i32::try_from(b) {
            Ok(b) => self.alu_imm(7, "cmp", a, b),
            Err(_) => {
                self.imm(RDX, b);
                self.cmp(a, RDX);
            }
        }
    }

    fn jump_if(&mut self, cond: Cond, to: Label) {
        self.jcc(cc(cond), to);
    }

    fn set_if(&mut self, cond: Cond, to: u8) {
        self.setcc(cc(cond), to);
    }

    fn jump_not_below(&mut self, to: Label) {
        self.jcc(ABOVE_EQUAL, to);
    }

    fn jump_zero(&mut self, a: u8, zero: bool, to: Label) {
        let at = self.here();
        self.rr(&[], true, &[0x85], a, a);
        self.note(at, || format!("test {0}, {0}", name(a)));
        self.jcc(cc(if zero { Cond::Eq } else { Cond::Ne }), to);
    }

    fn jump(&mut self, to: Label) {
        let at = self.here();
        self.put(&[0xE9]);
        self.0.fixup(to, 0);
        self.put(&[0; 4]);
        self.note(at, || format!("jmp L{}", to.0));
    }

    fn float(&mut self, op: FloatOp, to: u8, a: u8, b: u8) {
        let (code, text) = match op {
            FloatOp::Add => (0x58, "addsd"),
            FloatOp::Mul => (0x59, "mulsd"),
            FloatOp::Sub => (0x5C, "subsd"),
            FloatOp::Div => (0x5E, "divsd"),
        };
        // The first operand decides which NaN comes out, so they are never swapped.
        let b = if to == b && to != a {
            self.fmov(1, b);
            1
        } else {
            b
        };
        self.fmov(to, a);
        self.sse(0xF2, code, text, to, b);
    }

    fn fneg(&mut self, to: u8, a: u8) {
        self.float_sign(to, a, i64::MIN, 0x57, "xorpd");
    }

    fn fabs(&mut self, to: u8, a: u8) {
        self.float_sign(to, a, i64::MAX, 0x54, "andpd");
    }

    fn fsqrt(&mut self, to: u8, a: u8) {
        self.sse(0xF2, 0x51, "sqrtsd", to, a);
    }

    fn jump_float(&mut self, cond: Cond, a: u8, b: u8, when: bool, to: Label) {
        let code = self.float_flags(cond, a, b);
        match (cond, when) {
            (Cond::Eq, true) | (Cond::Ne, false) => {
                let unordered = self.0.label();
                self.jcc(PARITY, unordered);
                self.jcc(cc(Cond::Eq), to);
                self.0.bind(unordered);
            }
            (Cond::Eq | Cond::Ne, _) => {
                self.jcc(PARITY, to);
                self.jcc(cc(Cond::Ne), to);
            }
            // The other half of the condition codes is the opposite, unordered included.
            (_, when) => self.jcc(if when { code } else { code ^ 1 }, to),
        }
    }

    fn set_float(&mut self, cond: Cond, to: u8, a: u8, b: u8) {
        let code = self.float_flags(cond, a, b);
        if !matches!(cond, Cond::Eq | Cond::Ne) {
            return self.setcc(code, to);
        }
        let equal = cond == Cond::Eq;
        self.setcc(code, to);
        self.setcc(if equal { NO_PARITY } else { PARITY }, RAX);
        let (op, text) = if equal { (0x21, "and") } else { (0x09, "or") };
        self.alu(op, text, to, RAX);
    }

    fn to_float(&mut self, to: u8, a: u8) {
        // Clearing the register first cuts the dependency on what it held.
        let at = self.here();
        self.rr(&[], false, &[0x0F, 0x57], to, to);
        self.note(at, || format!("xorps xmm{to}, xmm{to}"));
        let at = self.here();
        self.rr(&[0xF2], true, &[0x0F, 0x2A], to, a);
        self.note(at, || format!("cvtsi2sd xmm{to}, {}", name(a)));
    }

    fn to_int(&mut self, to: u8, a: u8, slow: Label) {
        let at = self.here();
        self.rr(&[0xF2], true, &[0x0F, 0x2C], to, a);
        self.note(at, || format!("cvttsd2si {}, xmm{a}", name(to)));
        // The answer for everything out of range is `i64::MIN`, the only number that
        // overflows here.
        self.alu_imm(7, "cmp", to, 1);
        self.jcc(0, slow);
    }

    fn element(&mut self, to: u8, base: u8, index: u8) {
        let at = self.here();
        self.rx(&[], true, &[0x8B], to, base, index);
        self.note(at, || {
            format!("mov {}, [{}+{}*8]", name(to), name(base), name(index))
        });
    }

    fn set_element(&mut self, from: u8, base: u8, index: u8) {
        let at = self.here();
        self.rx(&[], true, &[0x89], from, base, index);
        self.note(at, || {
            format!("mov [{}+{}*8], {}", name(base), name(index), name(from))
        });
    }

    fn felement(&mut self, to: u8, base: u8, index: u8) {
        let at = self.here();
        self.rx(&[0xF2], false, &[0x0F, 0x10], to, base, index);
        self.note(at, || {
            format!("movsd xmm{to}, [{}+{}*8]", name(base), name(index))
        });
    }

    fn set_felement(&mut self, from: u8, base: u8, index: u8) {
        let at = self.here();
        self.rx(&[0xF2], false, &[0x0F, 0x11], from, base, index);
        self.note(at, || {
            format!("movsd [{}+{}*8], xmm{from}", name(base), name(index))
        });
    }

    fn call_helper(&mut self, address: usize) {
        self.call_address(address);
    }

    fn call(&mut self, to: Label) {
        let at = self.here();
        self.put(&[0xE8]);
        self.0.fixup(to, 0);
        self.put(&[0; 4]);
        self.note(at, || format!("call L{}", to.0));
    }

    fn call_address(&mut self, address: usize) {
        self.imm(RAX, address as i64);
        self.call_reg(RAX);
    }

    fn shift_frame(&mut self, bytes: i32) {
        self.alu_imm(0, "add", FRAME, bytes);
    }

    fn enter(&mut self) {
        // Calls need the stack on a multiple of 16.
        self.push(RAX);
    }

    fn leave(&mut self, returned: bool) {
        self.pop(RCX);
        self.imm(RDX, i64::from(!returned));
        self.ret();
    }

    fn jump_gave_up(&mut self, to: Label) {
        self.jump_zero(RDX, false, to);
    }

    fn unwind(&mut self) {
        self.ctx_load(RCX, ctx::UNWOUND);
        let at = self.here();
        // `mov [r15 + rcx*8 + SITES], rax`
        self.rex(true, RAX, RCX, CTX, false);
        self.put(&[0x89, 0x84, 0b11 << 6 | RCX << 3 | (CTX & 7)]);
        self.put(&ctx::SITES.to_le_bytes());
        self.note(at, || format!("mov [r15+rcx*8+{:#x}], rax", ctx::SITES));
        self.ctx_add(ctx::UNWOUND, 1);
        self.leave(false);
    }

    fn trampoline(&mut self) {
        for r in SAVED {
            self.push(r);
        }
        // Seven words with the return address: one more for a multiple of 16.
        self.push(RAX);
        self.mov(FRAME, RSI);
        self.mov(CTX, RDX);
        self.call_reg(RDI);
        self.ctx_store(RAX, ctx::INT);
        self.fstore_to(0, CTX, ctx::FLOAT);
        self.mov(RAX, RDX);
        self.pop(RCX);
        for r in SAVED.into_iter().rev() {
            self.pop(r);
        }
        self.ret();
    }
}
