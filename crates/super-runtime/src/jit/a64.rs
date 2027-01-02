//! AArch64.
//!
//! `x19` is the frame, `x20` the context; `x0`-`x8`, `x16`, `x17`, `d0` and `d1` are scratch.

use super::asm::{Asm, Code, Label, Pin, pins};
use super::exec::ctx;
use super::types::{Cond, FloatOp, IntOp};

const FRAME: u8 = 19;
const CTX: u8 = 20;
const LINK: u8 = 30;
const FP: u8 = 29;
const ZR: u8 = 31;
const SP: u8 = 31;
/// Scratch registers besides `S0`.
const S1: u8 = 17;
const S2: u8 = 8;

pub struct A64(Code);

/// How a distance is written: 26 bits for `b` and `bl`, 19 for the conditional ones.
const FAR: u8 = 0;
const NEAR: u8 = 1;

const CC_NAMES: [&str; 14] = [
    "eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le",
];
const HS: u32 = 2;
const LS: u32 = 9;

fn cc(cond: Cond) -> u32 {
    match cond {
        Cond::Eq => 0,
        Cond::Ne => 1,
        Cond::Ge => 10,
        Cond::Lt => 11,
        Cond::Gt => 12,
        Cond::Le => 13,
    }
}

/// The codes that deny every ordering with a NaN after `fcmp`.
fn float_cc(cond: Cond) -> u32 {
    match cond {
        Cond::Lt => 4,
        Cond::Le => LS,
        other => cc(other),
    }
}

impl A64 {
    fn put(&mut self, word: u32, text: impl FnOnce() -> String) {
        let at = self.0.bytes.len();
        self.0.bytes.extend_from_slice(&word.to_le_bytes());
        self.0.text(at, text);
    }

    fn jump_word(&mut self, word: u32, to: Label, how: u8, text: impl FnOnce() -> String) {
        self.0.fixup(to, how);
        self.put(word, text);
    }

    /// `op to, a, b` for the register forms.
    fn rrr(&mut self, base: u32, text: &str, to: u8, a: u8, b: u8) {
        let word = base | u32::from(b) << 16 | u32::from(a) << 5 | u32::from(to);
        // Number 31 stands for zero here, and for the stack pointer in `add_small`.
        let name = |r: u8| {
            if r == ZR {
                "xzr".into()
            } else {
                format!("x{r}")
            }
        };
        self.put(word, || {
            format!("{text} {}, {}, {}", name(to), name(a), name(b))
        });
    }

    fn fff(&mut self, base: u32, text: &str, to: u8, a: u8, b: u8) {
        let word = base | u32::from(b) << 16 | u32::from(a) << 5 | u32::from(to);
        self.put(word, || format!("{text} d{to}, d{a}, d{b}"));
    }

    fn ff(&mut self, base: u32, text: &str, to: u8, a: u8) {
        let word = base | u32::from(a) << 5 | u32::from(to);
        self.put(word, || format!("{text} d{to}, d{a}"));
    }

    /// Load or store of the word at `base + off`; `off` is a multiple of 8 below 32768.
    fn memory(&mut self, word: u32, text: &str, class: char, reg: u8, base: u8, off: u32) {
        debug_assert!(off.is_multiple_of(8) && off < 4096 * 8);
        let word = word | (off / 8) << 10 | u32::from(base) << 5 | u32::from(reg);
        self.put(word, || {
            format!("{text} {class}{reg}, [x{base}, #{off:#x}]")
        });
    }

    fn indexed(&mut self, word: u32, text: &str, class: char, reg: u8, base: u8, index: u8) {
        // `lsl #3` of a 64-bit index.
        let word = word | u32::from(index) << 16 | u32::from(base) << 5 | u32::from(reg);
        self.put(word, || {
            format!("{text} {class}{reg}, [x{base}, x{index}, lsl #3]")
        });
    }

    fn load_from(&mut self, to: u8, base: u8, off: u32) {
        self.memory(0xF940_0000, "ldr", 'x', to, base, off);
    }

    fn store_to(&mut self, from: u8, base: u8, off: u32) {
        self.memory(0xF900_0000, "str", 'x', from, base, off);
    }

    /// `add` or `sub` with a constant of up to 24 bits.
    fn add_small(&mut self, to: u8, a: u8, n: i64) {
        let (base, text) = if n < 0 {
            (0xD100_0000, "sub")
        } else {
            (0x9100_0000, "add")
        };
        let n = n.unsigned_abs() as u32;
        let regs = |a: u8| u32::from(a) << 5 | u32::from(to);
        let name = |r: u8| {
            if r == SP {
                "sp".into()
            } else {
                format!("x{r}")
            }
        };
        let mut a = a;
        if n >= 4096 {
            let high = n >> 12;
            self.put(base | 1 << 22 | high << 10 | regs(a), || {
                format!("{text} {}, {}, #{high:#x}, lsl #12", name(to), name(a))
            });
            a = to;
        }
        let low = n & 0xFFF;
        if low != 0 || n < 4096 {
            self.put(base | low << 10 | regs(a), || {
                format!("{text} {}, {}, #{low:#x}", name(to), name(a))
            });
        }
    }

    fn compare_small(&mut self, a: u8, n: u32) {
        let word = 0xF100_001F | n << 10 | u32::from(a) << 5;
        self.put(word, || format!("cmp x{a}, #{n}"));
    }

    fn cset(&mut self, code: u32, to: u8) {
        // `csinc to, xzr, xzr, not(code)`
        let word = 0x9A9F_07E0 | (code ^ 1) << 12 | u32::from(to);
        self.put(word, || format!("cset x{to}, {}", CC_NAMES[code as usize]));
    }

    fn b_cond(&mut self, code: u32, to: Label) {
        self.jump_word(0x5400_0000 | code, to, NEAR, || {
            format!("b.{} L{}", CC_NAMES[code as usize], to.0)
        });
    }

    fn fcmp(&mut self, a: u8, b: u8) {
        let word = 0x1E60_2000 | u32::from(b) << 16 | u32::from(a) << 5;
        self.put(word, || format!("fcmp d{a}, d{b}"));
    }

    fn blr(&mut self, r: u8) {
        self.put(0xD63F_0000 | u32::from(r) << 5, || format!("blr x{r}"));
    }

    fn ret(&mut self) {
        self.put(0xD65F_03C0, || "ret".into());
    }

    /// Shift by a constant. `bits` is below 64.
    fn shift_imm(&mut self, op: IntOp, to: u8, a: u8, bits: u32) {
        let (word, text) = match op {
            // `ubfm to, a, -bits mod 64, 63 - bits`
            IntOp::Shl => (
                0xD340_0000 | ((64 - bits) & 63) << 16 | (63 - bits) << 10,
                "lsl",
            ),
            IntOp::Shr => (0x9340_FC00 | bits << 16, "asr"),
            _ => (0xD340_FC00 | bits << 16, "lsr"),
        };
        self.put(word | u32::from(a) << 5 | u32::from(to), || {
            format!("{text} x{to}, x{a}, #{bits}")
        });
    }

    fn msub(&mut self, to: u8, quotient: u8, by: u8, a: u8) {
        let word = 0x9B00_8000
            | u32::from(by) << 16
            | u32::from(a) << 10
            | u32::from(quotient) << 5
            | u32::from(to);
        self.put(word, || format!("msub x{to}, x{quotient}, x{by}, x{a}"));
    }

    /// Store or load a pair at `[sp + off]`; `base` says which and of what.
    fn pair(&mut self, base: u32, text: &str, class: char, a: u8, b: u8, off: u32) {
        let word = base | (off / 8) << 15 | u32::from(b) << 10 | u32::from(SP) << 5 | u32::from(a);
        self.put(word, || {
            format!("{text} {class}{a}, {class}{b}, [sp, #{off:#x}]")
        });
    }
}

const STP: u32 = 0xA900_0000;
const LDP: u32 = 0xA940_0000;
const STP_D: u32 = 0x6D00_0000;
const LDP_D: u32 = 0x6D40_0000;

/// What the trampoline saves, in pairs.
const SAVED: [(u8, u8); 6] = [(FP, LINK), (19, 20), (21, 22), (23, 24), (25, 26), (27, 28)];
const SAVED_FLOATS: [(u8, u8); 4] = [(8, 9), (10, 11), (12, 13), (14, 15)];
const SAVED_BYTES: u32 = 160;

impl Asm for A64 {
    const TEMPS: &'static [u8] = &[9, 10, 11, 12, 13, 14, 15];
    const FLOAT_TEMPS: &'static [u8] = &[2, 3, 4, 5, 6, 7];
    const PINS: &'static [Pin] = &pins([
        (21, true),
        (22, true),
        (23, true),
        (24, true),
        (25, true),
        (26, true),
        (27, true),
        (28, true),
    ]);
    const FLOAT_PINS: &'static [Pin] = &pins([
        (8, true),
        (9, true),
        (10, true),
        (11, true),
        (12, true),
        (13, true),
        (14, true),
        (15, true),
    ]);
    const S0: u8 = 16;
    const ARGS: [u8; 3] = [0, 1, 2];
    const RESULT: u8 = 0;
    const FLOAT_RESULT: u8 = 0;

    fn new(code: Code) -> Self {
        Self(code)
    }

    fn code(&mut self) -> &mut Code {
        &mut self.0
    }

    fn link(&mut self) -> bool {
        for (at, target, how) in self.0.holes() {
            let words = (target as i64 - at as i64) / 4;
            let (bits, shift) = if how == FAR { (26, 0) } else { (19, 5) };
            let limit = 1i64 << (bits - 1);
            if !(-limit..limit).contains(&words) {
                return false;
            }
            let field = (words as u32 & ((1 << bits) - 1)) << shift;
            let hole = &mut self.0.bytes[at..at + 4];
            for (byte, bits) in hole.iter_mut().zip(field.to_le_bytes()) {
                *byte |= bits;
            }
        }
        true
    }

    fn mov(&mut self, to: u8, from: u8) {
        if to != from {
            let word = 0xAA00_03E0 | u32::from(from) << 16 | u32::from(to);
            self.put(word, || format!("mov x{to}, x{from}"));
        }
    }

    fn imm(&mut self, to: u8, value: i64) {
        // Start from all zeros or all ones, whichever leaves less to fill in.
        let halves: [u32; 4] = std::array::from_fn(|i| (value >> (16 * i)) as u32 & 0xFFFF);
        let count = |fill: u32| halves.iter().filter(|h| **h == fill).count();
        let negative = count(0xFFFF) > count(0);
        let fill = if negative { 0xFFFF } else { 0 };
        let mut first = true;
        for (i, half) in halves.into_iter().enumerate() {
            let last = i == 3 && first;
            if half == fill && !last {
                continue;
            }
            let (base, bits, text) = match (first, negative) {
                (true, true) => (0x9280_0000, !half & 0xFFFF, "movn"),
                (true, false) => (0xD280_0000, half, "movz"),
                (false, _) => (0xF280_0000, half, "movk"),
            };
            first = false;
            let word = base | (i as u32) << 21 | bits << 5 | u32::from(to);
            self.put(word, || {
                format!("{text} x{to}, #{bits:#x}, lsl #{}", 16 * i)
            });
        }
    }

    fn fmov(&mut self, to: u8, from: u8) {
        if to != from {
            self.ff(0x1E60_4000, "fmov", to, from);
        }
    }

    fn float_from_bits(&mut self, to: u8, from: u8) {
        let word = 0x9E67_0000 | u32::from(from) << 5 | u32::from(to);
        self.put(word, || format!("fmov d{to}, x{from}"));
    }

    fn float_to_bits(&mut self, to: u8, from: u8) {
        let word = 0x9E66_0000 | u32::from(from) << 5 | u32::from(to);
        self.put(word, || format!("fmov x{to}, d{from}"));
    }

    fn load(&mut self, to: u8, off: u32) {
        self.load_from(to, FRAME, off);
    }

    fn store(&mut self, from: u8, off: u32) {
        self.store_to(from, FRAME, off);
    }

    fn fload(&mut self, to: u8, off: u32) {
        self.memory(0xFD40_0000, "ldr", 'd', to, FRAME, off);
    }

    fn fstore(&mut self, from: u8, off: u32) {
        self.memory(0xFD00_0000, "str", 'd', from, FRAME, off);
    }

    fn address(&mut self, to: u8, off: u32) {
        self.add_small(to, FRAME, off.into());
    }

    fn ctx_store(&mut self, from: u8, off: u32) {
        self.store_to(from, CTX, off);
    }

    fn ctx_load(&mut self, to: u8, off: u32) {
        self.load_from(to, CTX, off);
    }

    fn ctx_add(&mut self, off: u32, n: i32) {
        self.load_from(S1, CTX, off);
        self.add_small(S1, S1, n.into());
        self.store_to(S1, CTX, off);
    }

    fn ctx_take(&mut self, off: u32, empty: Label) {
        self.load_from(S1, CTX, off);
        self.jump_zero(S1, true, empty);
        self.add_small(S1, S1, -1);
        self.store_to(S1, CTX, off);
    }

    fn int(&mut self, op: IntOp, to: u8, a: u8, b: u8) {
        let (base, text) = match op {
            IntOp::Add => (0x8B00_0000, "add"),
            IntOp::Sub => (0xCB00_0000, "sub"),
            // `madd` with nothing to add
            IntOp::Mul => (0x9B00_7C00, "mul"),
            IntOp::And => (0x8A00_0000, "and"),
            IntOp::Or => (0xAA00_0000, "orr"),
            IntOp::Xor => (0xCA00_0000, "eor"),
            // These look only at the low six bits of the count.
            IntOp::Shl => (0x9AC0_2000, "lsl"),
            IntOp::Shr => (0x9AC0_2800, "asr"),
            IntOp::UShr => (0x9AC0_2400, "lsr"),
        };
        self.rrr(base, text, to, a, b);
    }

    fn int_imm(&mut self, op: IntOp, to: u8, a: u8, imm: i64) {
        match op {
            IntOp::Shl | IntOp::Shr | IntOp::UShr => {
                self.shift_imm(op, to, a, (imm & 63) as u32);
            }
            IntOp::Add | IntOp::Sub if imm.unsigned_abs() < 1 << 24 => {
                self.add_small(to, a, if op == IntOp::Add { imm } else { -imm });
            }
            IntOp::Mul if imm > 0 && imm & (imm - 1) == 0 => {
                self.shift_imm(IntOp::Shl, to, a, imm.trailing_zeros());
            }
            _ => {
                self.imm(S1, imm);
                self.int(op, to, a, S1);
            }
        }
    }

    fn divide(&mut self, rem: bool, to: u8, a: u8, b: u8) {
        // `i64::MIN / -1` gives `i64::MIN` here, and nothing is left over.
        let quotient = if rem { S2 } else { to };
        let (a, b) = (a, b);
        self.rrr(0x9AC0_0C00, "sdiv", quotient, a, b);
        if rem {
            self.msub(to, quotient, b, a);
        }
    }

    fn divide_imm(&mut self, rem: bool, to: u8, a: u8, by: i64) {
        self.imm(S1, by);
        self.divide(rem, to, a, S1);
    }

    fn neg(&mut self, to: u8, a: u8) {
        self.rrr(0xCB00_0000, "sub", to, ZR, a);
    }

    fn not(&mut self, to: u8, a: u8) {
        self.rrr(0xAA20_0000, "orn", to, ZR, a);
    }

    fn abs(&mut self, to: u8, a: u8) {
        self.compare_small(a, 0);
        // `csneg to, a, a, pl`
        let word = 0xDA80_5400 | u32::from(a) << 16 | u32::from(a) << 5 | u32::from(to);
        self.put(word, || format!("csneg x{to}, x{a}, x{a}, pl"));
    }

    fn predecessor(&mut self, to: u8, a: u8) {
        self.compare_small(a, 0);
        self.cset(cc(Cond::Ne), S1);
        self.rrr(0xCB00_0000, "sub", to, a, S1);
    }

    fn cmp(&mut self, a: u8, b: u8) {
        let word = 0xEB00_001F | u32::from(b) << 16 | u32::from(a) << 5;
        self.put(word, || format!("cmp x{a}, x{b}"));
    }

    fn cmp_imm(&mut self, a: u8, b: i64) {
        match u32::try_from(b) {
            Ok(b) if b < 4096 => self.compare_small(a, b),
            _ => {
                self.imm(S1, b);
                self.cmp(a, S1);
            }
        }
    }

    fn jump_if(&mut self, cond: Cond, to: Label) {
        self.b_cond(cc(cond), to);
    }

    fn set_if(&mut self, cond: Cond, to: u8) {
        self.cset(cc(cond), to);
    }

    fn jump_not_below(&mut self, to: Label) {
        self.b_cond(HS, to);
    }

    fn jump_zero(&mut self, a: u8, zero: bool, to: Label) {
        let (base, text) = if zero {
            (0xB400_0000, "cbz")
        } else {
            (0xB500_0000, "cbnz")
        };
        self.jump_word(base | u32::from(a), to, NEAR, || {
            format!("{text} x{a}, L{}", to.0)
        });
    }

    fn jump(&mut self, to: Label) {
        self.jump_word(0x1400_0000, to, FAR, || format!("b L{}", to.0));
    }

    fn float(&mut self, op: FloatOp, to: u8, a: u8, b: u8) {
        let (base, text) = match op {
            FloatOp::Mul => (0x1E60_0800, "fmul"),
            FloatOp::Div => (0x1E60_1800, "fdiv"),
            FloatOp::Add => (0x1E60_2800, "fadd"),
            FloatOp::Sub => (0x1E60_3800, "fsub"),
        };
        self.fff(base, text, to, a, b);
    }

    fn fneg(&mut self, to: u8, a: u8) {
        self.ff(0x1E61_4000, "fneg", to, a);
    }

    fn fabs(&mut self, to: u8, a: u8) {
        self.ff(0x1E60_C000, "fabs", to, a);
    }

    fn fsqrt(&mut self, to: u8, a: u8) {
        self.ff(0x1E61_C000, "fsqrt", to, a);
    }

    fn jump_float(&mut self, cond: Cond, a: u8, b: u8, when: bool, to: Label) {
        self.fcmp(a, b);
        self.b_cond(float_cc(cond) ^ u32::from(!when), to);
    }

    fn set_float(&mut self, cond: Cond, to: u8, a: u8, b: u8) {
        self.fcmp(a, b);
        self.cset(float_cc(cond), to);
    }

    fn to_float(&mut self, to: u8, a: u8) {
        let word = 0x9E62_0000 | u32::from(a) << 5 | u32::from(to);
        self.put(word, || format!("scvtf d{to}, x{a}"));
    }

    fn to_int(&mut self, to: u8, a: u8, _slow: Label) {
        // Saturates, and turns a NaN into zero, as `as i64` does.
        let word = 0x9E78_0000 | u32::from(a) << 5 | u32::from(to);
        self.put(word, || format!("fcvtzs x{to}, d{a}"));
    }

    fn element(&mut self, to: u8, base: u8, index: u8) {
        self.indexed(0xF860_7800, "ldr", 'x', to, base, index);
    }

    fn set_element(&mut self, from: u8, base: u8, index: u8) {
        self.indexed(0xF820_7800, "str", 'x', from, base, index);
    }

    fn felement(&mut self, to: u8, base: u8, index: u8) {
        self.indexed(0xFC60_7800, "ldr", 'd', to, base, index);
    }

    fn set_felement(&mut self, from: u8, base: u8, index: u8) {
        self.indexed(0xFC20_7800, "str", 'd', from, base, index);
    }

    fn call_helper(&mut self, address: usize) {
        self.call_address(address);
    }

    fn call(&mut self, to: Label) {
        self.jump_word(0x9400_0000, to, FAR, || format!("bl L{}", to.0));
    }

    fn call_address(&mut self, address: usize) {
        self.imm(S1, address as i64);
        self.blr(S1);
    }

    fn shift_frame(&mut self, bytes: i32) {
        self.add_small(FRAME, FRAME, bytes.into());
    }

    fn enter(&mut self) {
        // `stp x29, x30, [sp, #-16]!`
        self.put(0xA9BF_7BFD, || "stp x29, x30, [sp, #-16]!".into());
    }

    fn leave(&mut self, returned: bool) {
        // The status goes into `x1`, the result into `x0`.
        self.imm(1, i64::from(!returned));
        self.put(0xA8C1_7BFD, || "ldp x29, x30, [sp], #16".into());
        self.ret();
    }

    fn jump_gave_up(&mut self, to: Label) {
        self.jump_zero(1, false, to);
    }

    fn unwind(&mut self) {
        self.load_from(S1, CTX, ctx::UNWOUND);
        self.add_small(S2, CTX, ctx::SITES.into());
        self.set_element(Self::S0, S2, S1);
        self.ctx_add(ctx::UNWOUND, 1);
        self.leave(false);
    }

    fn trampoline(&mut self) {
        self.add_small(SP, SP, -i64::from(SAVED_BYTES));
        for (i, (a, b)) in (0..).zip(SAVED) {
            self.pair(STP, "stp", 'x', a, b, 16 * i);
        }
        for (i, (a, b)) in (6..).zip(SAVED_FLOATS) {
            self.pair(STP_D, "stp", 'd', a, b, 16 * i);
        }
        self.mov(FRAME, 1);
        self.mov(CTX, 2);
        self.blr(0);
        self.ctx_store(0, ctx::INT);
        self.memory(0xFD00_0000, "str", 'd', 0, CTX, ctx::FLOAT);
        self.mov(0, 1);
        for (i, (a, b)) in (0..).zip(SAVED) {
            self.pair(LDP, "ldp", 'x', a, b, 16 * i);
        }
        for (i, (a, b)) in (6..).zip(SAVED_FLOATS) {
            self.pair(LDP_D, "ldp", 'd', a, b, 16 * i);
        }
        self.add_small(SP, SP, SAVED_BYTES.into());
        self.ret();
    }
}
