//! From typed instructions to machine code, in one pass.
//!
//! Every local has a place in the frame, and the most used numbers live in registers as well.
//! The operand stack exists only while compiling: an entry is a constant, a register, another
//! name for a local, or, when it has to be, its own place in the frame. At the start of each
//! block all entries are in their places.
//!
//! An exit writes registers back to the frame and leaves a [`Site`], which tells the VM what is
//! where. A caller whose callee gave up leaves one for its own frame, and so on up to the VM.

use super::asm::{Asm, Label, Pin};
use super::exec::helpers::Helper;
use super::exec::{ARRAY_WORDS, DATA, LEN, UNIQUE, ctx};
use super::types::{Callee, Cond, Inst, IntOp, Iter, Kind, Ret, Slot, State, Unit, Version};
use crate::bytecode::Chunk;

/// Where the VM finds a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// At this word of the frame.
    Frame(u32),
    /// Where the local is, which keeps it.
    Local(u16),
    /// Where the local was.
    Moved(u16),
    /// The same as this entry of the stack.
    Entry(u32),
    Const(u64),
}

/// The state of one frame where native code left it.
#[derive(Clone, Debug)]
pub struct Site {
    /// The function, as its position in the unit.
    pub version: usize,
    /// Position of the op that the VM goes on with. For a call, the call.
    pub pc: u32,
    /// The callee's frame follows, with these write-backs.
    pub call: Option<Option<u16>>,
    /// Native code had no room for the call.
    pub crowded: bool,
    pub locals: Vec<Slot>,
    pub stack: Vec<(Kind, Place)>,
    pub iters: Vec<Iter>,
}

/// Which words of a frame belong to what.
#[derive(Clone, Debug)]
pub struct Layout {
    locals: Vec<u32>,
    stack: Vec<u32>,
    pub words: u32,
}

impl Layout {
    fn new(version: &Version) -> Self {
        let mut words = 0;
        let mut place = |held: &super::types::Holds| {
            let at = words;
            words += held.words() as u32;
            at
        };
        let locals = version.held_locals.iter().map(&mut place).collect();
        let stack = version.held_stack.iter().map(&mut place).collect();
        Self {
            locals,
            stack,
            words,
        }
    }

    /// First word of a local.
    pub fn local(&self, slot: usize) -> u32 {
        self.locals[slot]
    }
}

/// A function that was compiled before.
#[derive(Clone, Debug)]
pub struct Compiled {
    pub address: usize,
    pub layout: Layout,
    pub ret: Ret,
}

/// Machine code of a unit, before it is put into memory.
pub struct Output<A> {
    pub asm: A,
    /// Offset of the trampoline, if one was asked for.
    pub trampoline: usize,
    /// Offset of each version.
    pub entries: Vec<usize>,
    pub layouts: Vec<Layout>,
    pub sites: Vec<Site>,
}

/// Registers of the locals of one version.
struct Pins(Vec<Option<(bool, Pin)>>);

/// Emit `unit`. `first_site` is the number of its first site, and `done` looks up a version
/// that was compiled before.
pub fn emit<A: Asm>(
    chunk: &Chunk,
    unit: &Unit,
    asm: A,
    first_site: u64,
    done: &dyn Fn(usize) -> Compiled,
) -> Option<Output<A>> {
    let mut asm = asm;
    let layouts: Vec<_> = unit.versions.iter().map(Layout::new).collect();
    let trampoline = asm.code().label();
    asm.code().bind(trampoline);
    asm.trampoline();
    let unwind = asm.code().label();
    asm.code().bind(unwind);
    asm.unwind();
    let entries: Vec<_> = unit.versions.iter().map(|_| asm.code().label()).collect();
    let mut sites = Vec::new();
    for (index, version) in unit.versions.iter().enumerate() {
        let blocks = version.blocks.keys();
        let mut generator = Gen {
            blocks: blocks.map(|pc| (*pc, asm.code().label())).collect(),
            pins: Pins::new::<A>(version),
            asm,
            chunk,
            unit,
            index,
            layouts: &layouts,
            entries: &entries,
            done,
            v: version,
            layout: &layouts[index],
            unwind,
            first_site,
            sites,
            locals: Vec::new(),
            iters: Vec::new(),
            stack: Vec::new(),
            pc: 0,
            hint: None,
            cold: Vec::new(),
        };
        generator.version(entries[index]);
        (asm, sites) = (generator.asm, generator.sites);
    }
    if !asm.link() {
        return None;
    }
    let entries = entries.iter().map(|l| asm.code().offset(*l)).collect();
    let trampoline = asm.code().offset(trampoline);
    Some(Output {
        asm,
        trampoline,
        entries,
        layouts,
        sites,
    })
}

impl Pins {
    /// The numbers that are used most, loops counting for more.
    fn new<A: Asm>(v: &Version) -> Self {
        let mut uses = vec![0u64; v.held_locals.len()];
        for block in v.blocks.values() {
            let mut weight = 1;
            for inst in &block.code {
                let mut used = |slot: u16| uses[usize::from(slot)] += weight;
                match inst {
                    Inst::At(pc) => {
                        let depth = v.body.depth.get(*pc as usize - v.body.range.start);
                        weight = 1 << (3 * depth.copied().unwrap_or(0));
                    }
                    Inst::Load(slot) | Inst::Store(slot) => used(*slot),
                    Inst::ElementOf { index, .. } => used(*index),
                    _ => {}
                }
            }
        }
        let mut pins = vec![None; uses.len()];
        for (float, registers) in [(false, A::PINS), (true, A::FLOAT_PINS)] {
            let mut candidates: Vec<_> = (0..uses.len())
                .filter(|slot| {
                    let held = v.held_locals[*slot];
                    uses[*slot] > 1 && !held.array && held.float == float && held.int != float
                })
                .collect();
            candidates.sort_by_key(|slot| std::cmp::Reverse(uses[*slot]));
            for (slot, pin) in candidates.into_iter().zip(registers) {
                pins[slot] = Some((float, *pin));
            }
        }
        Self(pins)
    }
}

/// Where a stack entry is while compiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loc {
    /// Its own place in the frame.
    Home,
    Const(u64),
    Reg(u8),
    FloatReg(u8),
    /// The same as this local, or as the entry below that took its array over.
    Local(u16),
    /// An array that moved out of this local but not out of its place. The lowest entry for it.
    Moved(u16),
}

type Entry = (Kind, Loc);

/// What a stretch of code out of the way needs to know.
#[derive(Clone)]
struct Snapshot {
    pc: u32,
    locals: Vec<Slot>,
    iters: Vec<Iter>,
    stack: Vec<Entry>,
}

/// Code that is rarely run. It is placed after the function.
enum Cold {
    Exit {
        label: Label,
        at: Snapshot,
        crowded: bool,
    },
    /// The way to another block that has something to do.
    Edge { label: Label, at: Snapshot, to: u32 },
    /// The callee of the call at this site gave up.
    Unwind { label: Label, site: u64 },
    /// Make an array the only reference to its elements.
    Own {
        label: Label,
        back: Label,
        at: Snapshot,
        kind: Kind,
        words: u32,
    },
    ToInt {
        label: Label,
        back: Label,
        at: Snapshot,
        to: u8,
        from: u8,
    },
}

/// An argument of a helper.
#[derive(Clone, Copy)]
enum Arg {
    Imm(u64),
    /// The address of a word of the frame.
    Address(u32),
    Word(u32),
    Reg(u8),
    FloatReg(u8),
}

struct Gen<'a, A> {
    asm: A,
    chunk: &'a Chunk,
    unit: &'a Unit,
    /// Position of `v` in the unit.
    index: usize,
    layouts: &'a [Layout],
    entries: &'a [Label],
    done: &'a dyn Fn(usize) -> Compiled,
    v: &'a Version,
    layout: &'a Layout,
    blocks: std::collections::BTreeMap<u32, Label>,
    pins: Pins,
    unwind: Label,
    first_site: u64,
    sites: Vec<Site>,
    locals: Vec<Slot>,
    iters: Vec<Iter>,
    stack: Vec<Entry>,
    pc: u32,
    /// The next instruction stores into this local.
    hint: Option<u16>,
    cold: Vec<Cold>,
}

fn bytes(word: u32) -> u32 {
    word * 8
}

impl<A: Asm> Gen<'_, A> {
    fn version(&mut self, entry: Label) {
        self.asm.code().bind(entry);
        self.asm.enter();
        let start = self.v.key.pc;
        self.start_block(start);
        for (slot, float, pin) in self.pinned() {
            self.load_pin(slot, float, pin);
        }
        let order: Vec<u32> = self.blocks.keys().copied().collect();
        if order[0] != start {
            let label = self.blocks[&start];
            self.asm.jump(label);
        }
        for (i, pc) in order.iter().enumerate() {
            self.block(*pc, order.get(i + 1).copied());
        }
        while let Some(cold) = self.cold.pop() {
            self.cold(cold);
        }
    }

    fn start_block(&mut self, pc: u32) {
        let State {
            locals,
            stack,
            iters,
        } = &self.v.blocks[&pc].state;
        self.pc = pc;
        self.locals.clone_from(locals);
        self.iters.clone_from(iters);
        self.stack = stack.iter().map(|kind| (*kind, Loc::Home)).collect();
    }

    fn block(&mut self, pc: u32, next: Option<u32>) {
        self.start_block(pc);
        let label = self.blocks[&pc];
        self.asm.code().bind(label);
        let v = self.v;
        let code = &v.blocks[&pc].code;
        let mut at = 0;
        while let Some(inst) = code.get(at) {
            at += 1;
            // Comparisons go into the branch that follows them.
            if let Inst::IntCmp(cond) | Inst::FloatCmp(cond) = inst {
                let float = matches!(inst, Inst::FloatCmp(_));
                let (mut end, mut negated) = (at, false);
                let branch = loop {
                    match code.get(end) {
                        Some(Inst::At(_)) => {}
                        Some(Inst::BoolNot) => negated = !negated,
                        Some(Inst::Branch { to, when, close }) => {
                            break Some((*to, *when != negated, *close));
                        }
                        _ => break None,
                    }
                    end += 1;
                };
                if let Some((to, when, close)) = branch {
                    self.compare_branch(*cond, float, to, when, close);
                    at = end + 1;
                    continue;
                }
            }
            let following = code[at..].iter().find(|i| !matches!(i, Inst::At(_)));
            self.hint = match following {
                Some(Inst::Store(slot)) => Some(*slot),
                _ => None,
            };
            self.inst(inst, next);
        }
    }

    // --- Places -------------------------------------------------------------------------

    /// First word of the place of the stack entry `index`, counted from the bottom.
    fn home(&self, index: usize) -> u32 {
        self.layout.stack[index]
    }

    fn slot(&self, slot: u16) -> Slot {
        let known = self.locals.get(usize::from(slot));
        known.copied().unwrap_or(Slot::Dead)
    }

    fn set_slot(&mut self, slot: u16, to: Slot) {
        let slot = usize::from(slot);
        if self.locals.len() <= slot {
            self.locals.resize(slot + 1, Slot::Dead);
        }
        self.locals[slot] = to;
    }

    fn word_of(&self, slot: u16) -> u32 {
        self.layout.local(slot.into())
    }

    fn pin(&self, slot: u16) -> Option<(bool, Pin)> {
        self.pins.0[usize::from(slot)]
    }

    /// The registers that hold a local now.
    fn pinned(&self) -> Vec<(u16, bool, Pin)> {
        let held = self.locals.iter().zip(&self.pins.0).enumerate();
        held.filter_map(|(slot, (known, pin))| match (known, pin) {
            (Slot::Is(Kind::Null) | Slot::Dead | Slot::Opaque, _) | (_, None) => None,
            (Slot::Is(_), Some((float, pin))) => Some((slot as u16, *float, *pin)),
        })
        .collect()
    }

    fn load_pin(&mut self, slot: u16, float: bool, pin: Pin) {
        let off = bytes(self.word_of(slot));
        if float {
            self.asm.fload(pin.reg, off);
        } else {
            self.asm.load(pin.reg, off);
        }
    }

    fn save_pin(&mut self, slot: u16, float: bool, pin: Pin) {
        let off = bytes(self.word_of(slot));
        if float {
            self.asm.fstore(pin.reg, off);
        } else {
            self.asm.store(pin.reg, off);
        }
    }

    fn copy_words(&mut self, from: u32, to: u32, count: usize) {
        for i in 0..count as u32 {
            self.asm.load(A::S0, bytes(from + i));
            self.asm.store(A::S0, bytes(to + i));
        }
    }

    // --- Operands -----------------------------------------------------------------------

    fn index(&self, depth: usize) -> usize {
        self.stack.len() - 1 - depth
    }

    /// A register that no entry uses. The three topmost entries keep theirs.
    fn free_reg(&mut self, float: bool) -> u8 {
        let registers = if float { A::FLOAT_TEMPS } else { A::TEMPS };
        let holds = |loc: Loc, r: u8| loc == if float { Loc::FloatReg(r) } else { Loc::Reg(r) };
        let free = |stack: &[Entry]| {
            let mut free = registers.iter().copied();
            free.find(|r| !stack.iter().any(|(_, loc)| holds(*loc, *r)))
        };
        if let Some(r) = free(&self.stack) {
            return r;
        }
        let spilled = self.stack.iter().position(|(_, loc)| {
            matches!(
                (loc, float),
                (Loc::Reg(_), false) | (Loc::FloatReg(_), true)
            )
        });
        self.settle_entry(spilled.expect("a register is in use"));
        free(&self.stack).expect("one register was just freed")
    }

    /// The integer or bool at `depth`, in a register.
    fn int(&mut self, depth: usize) -> u8 {
        let index = self.index(depth);
        let loc = self.stack[index].1;
        match loc {
            Loc::Reg(r) => return r,
            Loc::Local(slot) => {
                if let Some((_, pin)) = self.pin(slot) {
                    return pin.reg;
                }
            }
            _ => {}
        }
        let r = self.free_reg(false);
        match loc {
            Loc::Const(bits) => self.asm.imm(r, bits as i64),
            Loc::Local(slot) => {
                let word = self.word_of(slot);
                self.asm.load(r, bytes(word));
            }
            _ => {
                let word = self.home(index);
                self.asm.load(r, bytes(word));
            }
        }
        self.stack[index].1 = Loc::Reg(r);
        r
    }

    fn float(&mut self, depth: usize) -> u8 {
        let index = self.index(depth);
        let loc = self.stack[index].1;
        match loc {
            Loc::FloatReg(r) => return r,
            Loc::Local(slot) => {
                if let Some((_, pin)) = self.pin(slot) {
                    return pin.reg;
                }
            }
            _ => {}
        }
        let r = self.free_reg(true);
        match loc {
            Loc::Const(bits) => {
                self.asm.imm(A::S0, bits as i64);
                self.asm.float_from_bits(r, A::S0);
            }
            Loc::Local(slot) => {
                let word = self.word_of(slot);
                self.asm.fload(r, bytes(word));
            }
            _ => {
                let word = self.home(index);
                self.asm.fload(r, bytes(word));
            }
        }
        self.stack[index].1 = Loc::FloatReg(r);
        r
    }

    fn constant(&self, depth: usize) -> Option<i64> {
        match self.stack[self.index(depth)].1 {
            Loc::Const(bits) => Some(bits as i64),
            _ => None,
        }
    }

    /// Where the result of an instruction goes whose operands are off the stack: straight into
    /// the local that it is stored in next, if nobody else needs what that holds.
    fn result(&mut self, kind: Kind) -> u8 {
        let float = kind == Kind::Float;
        if let Some(slot) = self.hint
            && let Some((_, pin)) = self.pin(slot)
            && !self.stack.iter().any(|(_, loc)| *loc == Loc::Local(slot))
        {
            self.stack.push((kind, Loc::Local(slot)));
            return pin.reg;
        }
        let r = self.free_reg(float);
        let loc = if float { Loc::FloatReg(r) } else { Loc::Reg(r) };
        self.stack.push((kind, loc));
        r
    }

    fn drop_entries(&mut self, count: usize) {
        self.stack.truncate(self.stack.len() - count);
    }

    /// Give the entry `index` its own copy in its place in the frame.
    fn settle_entry(&mut self, index: usize) {
        let (kind, loc) = self.stack[index];
        let home = self.home(index);
        match loc {
            Loc::Home => return,
            Loc::Const(_) if kind == Kind::Null => return,
            Loc::Const(bits) => {
                self.asm.imm(A::S0, bits as i64);
                self.asm.store(A::S0, bytes(home));
            }
            Loc::Reg(r) => self.asm.store(r, bytes(home)),
            Loc::FloatReg(r) => self.asm.fstore(r, bytes(home)),
            Loc::Local(slot) if kind.is_array() => {
                let from = self.word_of(slot);
                self.helper(
                    Helper::Share(kind),
                    &[Arg::Address(from), Arg::Address(home)],
                );
            }
            Loc::Local(slot) => {
                let from = self.word_of(slot);
                match self.pin(slot) {
                    Some((true, pin)) => self.asm.fstore(pin.reg, bytes(home)),
                    Some((false, pin)) => self.asm.store(pin.reg, bytes(home)),
                    None => self.copy_words(from, home, 1),
                }
            }
            Loc::Moved(slot) => {
                for other in index + 1..self.stack.len() {
                    if self.stack[other].1 == Loc::Local(slot) {
                        self.settle_entry(other);
                    }
                }
                let from = self.word_of(slot);
                self.copy_words(from, home, ARRAY_WORDS);
            }
        }
        self.stack[index].1 = Loc::Home;
    }

    /// Get the entries out of the registers that a call overwrites.
    fn settle_registers(&mut self) {
        for index in 0..self.stack.len() {
            if matches!(self.stack[index].1, Loc::Reg(_) | Loc::FloatReg(_)) {
                self.settle_entry(index);
            }
        }
    }

    /// Give entries that are just another name for `slot`, which is about to change, their own
    /// copy.
    fn unalias(&mut self, slot: u16) {
        for index in 0..self.stack.len() {
            let (kind, loc) = self.stack[index];
            if loc != Loc::Local(slot) && loc != Loc::Moved(slot) {
                continue;
            }
            match self.pin(slot) {
                Some((float, pin)) if !kind.is_array() => {
                    let r = self.free_reg(float);
                    if float {
                        self.asm.fmov(r, pin.reg);
                        self.stack[index].1 = Loc::FloatReg(r);
                    } else {
                        self.asm.mov(r, pin.reg);
                        self.stack[index].1 = Loc::Reg(r);
                    }
                }
                _ => self.settle_entry(index),
            }
        }
    }

    // --- Helpers ------------------------------------------------------------------------

    fn arg(&self, depth: usize) -> Arg {
        let index = self.index(depth);
        match self.stack[index].1 {
            Loc::Home => Arg::Word(self.home(index)),
            Loc::Const(bits) => Arg::Imm(bits),
            Loc::Reg(r) => Arg::Reg(r),
            Loc::FloatReg(r) => Arg::FloatReg(r),
            Loc::Local(slot) | Loc::Moved(slot) => match self.pin(slot) {
                Some((true, pin)) => Arg::FloatReg(pin.reg),
                Some((false, pin)) => Arg::Reg(pin.reg),
                None => Arg::Word(self.word_of(slot)),
            },
        }
    }

    /// Call a helper. No stack entry is left in a register, and locals keep theirs. The result is
    /// in `A::RESULT`.
    fn helper(&mut self, helper: Helper, args: &[Arg]) {
        self.settle_registers();
        let pins = self.pinned();
        let lost = || pins.iter().filter(|(_, _, pin)| !pin.kept);
        for (slot, float, pin) in lost() {
            self.save_pin(*slot, *float, *pin);
        }
        self.call_helper(helper, args);
        for (slot, float, pin) in lost() {
            self.load_pin(*slot, *float, *pin);
        }
    }

    fn call_helper(&mut self, helper: Helper, args: &[Arg]) {
        for (arg, to) in args.iter().zip(A::ARGS) {
            match *arg {
                Arg::Imm(bits) => self.asm.imm(to, bits as i64),
                Arg::Address(word) => self.asm.address(to, bytes(word)),
                Arg::Word(word) => self.asm.load(to, bytes(word)),
                Arg::Reg(r) => self.asm.mov(to, r),
                Arg::FloatReg(r) => self.asm.float_to_bits(to, r),
            }
        }
        self.asm.call_helper(helper.address());
    }

    /// Drop the array whose words start at `word`.
    fn drop_array(&mut self, kind: Kind, word: u32) {
        self.helper(Helper::Drop(kind), &[Arg::Word(word)]);
    }

    /// Forget the topmost entry, and drop it if it is an array of its own.
    fn pop(&mut self) {
        let Some((kind, loc)) = self.stack.pop() else {
            return;
        };
        match loc {
            Loc::Home if kind.is_array() => {
                let word = self.home(self.stack.len());
                self.drop_array(kind, word);
            }
            Loc::Moved(slot) => {
                let word = self.word_of(slot);
                self.drop_array(kind, word);
            }
            _ => {}
        }
    }

    /// First word of the array at `depth`.
    fn array(&self, depth: usize) -> u32 {
        let index = self.index(depth);
        match self.stack[index].1 {
            Loc::Local(slot) | Loc::Moved(slot) => self.word_of(slot),
            _ => self.home(index),
        }
    }

    // --- Ways out -----------------------------------------------------------------------

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            pc: self.pc,
            locals: self.locals.clone(),
            iters: self.iters.clone(),
            stack: self.stack.clone(),
        }
    }

    fn restore(&mut self, at: Snapshot) {
        self.pc = at.pc;
        self.locals = at.locals;
        self.iters = at.iters;
        self.stack = at.stack;
        self.hint = None;
    }

    /// Where to jump to leave everything from the current op on to the VM.
    fn exit(&mut self) -> Label {
        self.exit_as(false)
    }

    fn exit_as(&mut self, crowded: bool) -> Label {
        let label = self.asm.code().label();
        let at = self.snapshot();
        self.cold.push(Cold::Exit { label, at, crowded });
        label
    }

    fn site(&mut self, call: Option<Option<u16>>, crowded: bool, locals: Vec<Slot>) -> u64 {
        let stack = self.stack.iter().enumerate();
        let stack = stack.map(|(index, (kind, loc))| {
            let place = match *loc {
                Loc::Const(bits) => Place::Const(bits),
                Loc::Local(slot)
                    if kind.is_array() && locals[usize::from(slot)] != Slot::Is(*kind) =>
                {
                    let owner = self.stack.iter().position(|(_, l)| *l == Loc::Moved(slot));
                    Place::Entry(owner.expect("some entry owns the array") as u32)
                }
                Loc::Local(slot) => Place::Local(slot),
                Loc::Moved(slot) => Place::Moved(slot),
                _ => Place::Frame(self.home(index)),
            };
            (*kind, place)
        });
        let stack = stack.collect();
        let site = Site {
            version: self.index,
            pc: self.pc,
            call,
            crowded,
            locals,
            stack,
            iters: self.iters.clone(),
        };
        self.sites.push(site);
        self.first_site + self.sites.len() as u64 - 1
    }

    /// Hand the frame over to the VM.
    fn give_up(&mut self, crowded: bool) {
        for (index, (_, loc)) in self.stack.clone().into_iter().enumerate() {
            let word = bytes(self.home(index));
            match loc {
                Loc::Reg(r) => self.asm.store(r, word),
                Loc::FloatReg(r) => self.asm.fstore(r, word),
                _ => {}
            }
        }
        for (slot, float, pin) in self.pinned() {
            self.save_pin(slot, float, pin);
        }
        let site = self.site(None, crowded, self.locals.clone());
        self.leave(site);
    }

    fn leave(&mut self, site: u64) {
        self.asm.imm(A::S0, site as i64);
        self.asm.jump(self.unwind);
    }

    /// Whether the block at `to` can begin in the current state.
    fn fits(&self, to: u32) -> bool {
        let Some(block) = self.v.blocks.get(&to) else {
            return false;
        };
        let state = &block.state;
        let kinds = self.stack.iter().map(|(kind, _)| kind);
        kinds.eq(&state.stack)
            && self.iters == state.iters
            && (0..)
                .zip(&state.locals)
                .all(|(slot, known)| *known == Slot::Dead || *known == self.slot(slot))
    }

    /// Arrays in locals that the block at `to` has no use for.
    fn dead_arrays(&self, to: u32) -> Vec<(Kind, u16)> {
        let state = &self.v.blocks[&to].state;
        let arrays = self.locals.iter().enumerate();
        arrays
            .filter_map(|(slot, known)| match known {
                Slot::Is(kind) if kind.is_array() => {
                    let wanted = state.locals.get(slot).copied().unwrap_or(Slot::Dead);
                    (wanted == Slot::Dead).then_some((*kind, slot as u16))
                }
                _ => None,
            })
            .collect()
    }

    /// Bring everything into the shape that the block at `to` expects, and go there. Without a
    /// jump if it comes `next`.
    fn go(&mut self, to: u32, next: Option<u32>) {
        if !self.fits(to) {
            self.pc = to;
            return self.give_up(false);
        }
        for index in 0..self.stack.len() {
            self.settle_entry(index);
        }
        for (kind, slot) in self.dead_arrays(to) {
            let word = self.word_of(slot);
            self.set_slot(slot, Slot::Dead);
            self.drop_array(kind, word);
        }
        if next != Some(to) {
            let label = self.blocks[&to];
            self.asm.jump(label);
        }
    }

    /// Where a conditional jump to `to` goes.
    fn way(&mut self, to: u32, close: bool) -> Label {
        let mut at = self.snapshot();
        if close {
            // The array of the loop is one of the locals that the target does not know.
            at.iters.pop();
        }
        let label = self.asm.code().label();
        let here = std::mem::replace(&mut self.iters, at.iters.clone());
        let nothing_to_do = self.fits(to)
            && self.dead_arrays(to).is_empty()
            && self.stack.iter().all(|(_, loc)| *loc == Loc::Home);
        self.iters = here;
        if nothing_to_do {
            return self.blocks[&to];
        }
        self.cold.push(Cold::Edge { label, at, to });
        label
    }

    fn cold(&mut self, cold: Cold) {
        match cold {
            Cold::Exit { label, at, crowded } => {
                self.asm.code().bind(label);
                self.restore(at);
                self.give_up(crowded);
            }
            Cold::Edge { label, at, to } => {
                self.asm.code().bind(label);
                self.restore(at);
                self.go(to, None);
            }
            Cold::Unwind { label, site } => {
                self.asm.code().bind(label);
                self.leave(site);
            }
            Cold::Own {
                label,
                back,
                at,
                kind,
                words,
            } => {
                self.asm.code().bind(label);
                self.restore(at);
                self.around(None, |g| {
                    g.call_helper(Helper::Own(kind), &[Arg::Address(words)]);
                });
                self.asm.jump(back);
            }
            Cold::ToInt {
                label,
                back,
                at,
                to,
                from,
            } => {
                self.asm.code().bind(label);
                self.restore(at);
                self.around(Some(to), |g| {
                    g.call_helper(Helper::FloatToInt, &[Arg::FloatReg(from)]);
                    g.asm.mov(to, A::RESULT);
                });
                self.asm.jump(back);
            }
        }
    }

    /// Run `call` and leave every register as it was, except `result`.
    fn around(&mut self, result: Option<u8>, call: impl FnOnce(&mut Self)) {
        let mut saved = Vec::new();
        for (index, (_, loc)) in self.stack.iter().enumerate() {
            match loc {
                Loc::Reg(r) if Some(*r) != result => saved.push((false, *r, self.home(index))),
                Loc::FloatReg(r) => saved.push((true, *r, self.home(index))),
                _ => {}
            }
        }
        for (slot, float, pin) in self.pinned() {
            if !pin.kept && (float || Some(pin.reg) != result) {
                saved.push((float, pin.reg, self.word_of(slot)));
            }
        }
        for (float, r, word) in &saved {
            if *float {
                self.asm.fstore(*r, bytes(*word));
            } else {
                self.asm.store(*r, bytes(*word));
            }
        }
        call(self);
        for (float, r, word) in &saved {
            if *float {
                self.asm.fload(*r, bytes(*word));
            } else {
                self.asm.load(*r, bytes(*word));
            }
        }
    }

    // --- Instructions -------------------------------------------------------------------

    fn inst(&mut self, inst: &Inst, next: Option<u32>) {
        match *inst {
            Inst::At(pc) => {
                self.pc = pc;
                let chunk = self.chunk;
                self.asm.code().remark(|| {
                    let op = chunk.ops.get(pc as usize);
                    op.map_or_else(String::new, |op| format!("@{pc} {op:?}"))
                });
            }
            Inst::Const(kind, bits) => self.stack.push((kind, Loc::Const(bits))),
            Inst::Load(slot) => {
                if let Slot::Is(kind) = self.slot(slot) {
                    self.stack.push((kind, Loc::Local(slot)));
                }
            }
            Inst::Take(slot) => {
                if let Slot::Is(kind) = self.slot(slot) {
                    // An entry that shares the array becomes its owner and saves a copy.
                    let alias = self.stack.iter().position(|(_, l)| *l == Loc::Local(slot));
                    self.stack.push((kind, Loc::Local(slot)));
                    let owner = alias.unwrap_or(self.stack.len() - 1);
                    self.stack[owner].1 = Loc::Moved(slot);
                    self.set_slot(slot, Slot::Is(Kind::Null));
                }
            }
            Inst::Store(slot) => self.store(slot),
            Inst::Pop => self.pop(),
            Inst::Dup => self.dup(),
            Inst::ToFloat(depth) => self.to_float(depth),
            Inst::ToInt(depth) => self.to_int(depth),
            Inst::AsInt(depth) => {
                let index = self.index(depth);
                self.stack[index].0 = Kind::Int;
            }
            Inst::Truth(depth) => self.truth(depth),
            Inst::Int(op) => self.int_op(op),
            Inst::IntImm(op, imm) => {
                let a = self.int(0);
                let kind = self.stack[self.index(0)].0;
                self.drop_entries(1);
                let to = self.result(kind);
                self.asm.int_imm(op, to, a, imm);
            }
            Inst::Divide { rem } => self.divide(rem),
            Inst::IntNeg => self.int_unary(A::neg),
            Inst::IntNot => self.int_unary(A::not),
            Inst::IntAbs => self.int_unary(A::abs),
            Inst::Predecessor => self.int_unary(A::predecessor),
            Inst::BoolNot => {
                let a = self.int(0);
                self.drop_entries(1);
                let to = self.result(Kind::Bool);
                self.asm.int_imm(IntOp::Xor, to, a, 1);
            }
            Inst::Float(op) => {
                let (a, b) = (self.float(1), self.float(0));
                self.drop_entries(2);
                let to = self.result(Kind::Float);
                self.asm.float(op, to, a, b);
            }
            Inst::FloatNeg => self.float_unary(A::fneg),
            Inst::FloatAbs => self.float_unary(A::fabs),
            Inst::FloatSqrt => self.float_unary(A::fsqrt),
            Inst::FloatRem => self.math(Helper::FloatRem, None, 2),
            Inst::Round => self.math(Helper::Round, None, 2),
            Inst::MathOne(f) => self.math(Helper::MathOne, Some(f as usize), 1),
            Inst::MathTwo(f) => self.math(Helper::MathTwo, Some(f as usize), 2),
            Inst::IntCmp(cond) => {
                self.compare_ints();
                self.drop_entries(2);
                let to = self.result(Kind::Bool);
                self.asm.set_if(cond, to);
            }
            Inst::FloatCmp(cond) => {
                let (a, b) = (self.float(1), self.float(0));
                self.drop_entries(2);
                let to = self.result(Kind::Bool);
                self.asm.set_float(cond, to, a, b);
            }
            Inst::Element => self.element(),
            Inst::SetElement => self.set_element(),
            Inst::ElementOf { array, index } => self.element_of(array, index),
            Inst::Length => {
                let word = self.array(0);
                // The array may be dropped before its length is used.
                self.asm.load(A::S0, bytes(word) + LEN);
                self.finish_array(Kind::Int);
            }
            Inst::LengthOf(slot) => {
                let word = self.word_of(slot);
                let to = self.result(Kind::Int);
                self.asm.load(to, bytes(word) + LEN);
            }
            Inst::Append => {
                self.own_entry(1);
                self.settle_registers();
                let (kind, word) = (self.stack[self.index(1)].0, self.array(1));
                let args = [Arg::Address(word), self.arg(0)];
                self.helper(Helper::Push(kind), &args);
                self.drop_entries(1);
            }
            Inst::NewArray => self.new_array(),
            Inst::AssertEq => self.assert_eq(),
            Inst::IterOpen(iter) => self.iters.push(iter),
            Inst::IterClose => {
                self.iters.pop();
                // Its slots come after those of the loops that go on.
                let first = self.v.body.locals + self.iters.len() * super::types::ITER_SLOTS;
                let array = first as u16 + 1;
                if let Slot::Is(kind) = self.slot(array)
                    && kind.is_array()
                {
                    let word = self.word_of(array);
                    self.set_slot(array, Slot::Dead);
                    self.drop_array(kind, word);
                }
            }
            Inst::Branch { to, when, close } => self.branch(to, when, close),
            Inst::Jump(to) => self.go(to, next),
            Inst::Call { callee, args, back } => self.call(callee, args.into(), back),
            Inst::Return => self.ret(),
            Inst::Exit => self.give_up(false),
        }
    }

    fn store(&mut self, slot: u16) {
        let Some((kind, loc)) = self.stack.pop() else {
            return;
        };
        let there = match loc {
            Loc::Local(from) if kind.is_array() => {
                from == slot && self.slot(slot) == Slot::Is(kind)
            }
            Loc::Local(from) | Loc::Moved(from) => from == slot,
            _ => false,
        };
        if there {
            return self.set_slot(slot, Slot::Is(kind));
        }
        // `unalias` may need registers, and must not hand out the one of this entry.
        self.stack.push((kind, loc));
        self.unalias(slot);
        if let Slot::Is(old) = self.slot(slot)
            && old.is_array()
        {
            let word = self.word_of(slot);
            self.set_slot(slot, Slot::Dead);
            self.drop_array(old, word);
        }
        let to = self.word_of(slot);
        if kind.is_array() {
            if let Loc::Local(from) = self.stack[self.index(0)].1 {
                let from = self.word_of(from);
                self.helper(Helper::Share(kind), &[Arg::Address(from), Arg::Address(to)]);
            } else {
                let from = self.array(0);
                self.copy_words(from, to, ARRAY_WORDS);
            }
        } else if kind != Kind::Null {
            self.store_number(kind, slot, to);
        }
        self.drop_entries(1);
        self.set_slot(slot, Slot::Is(kind));
    }

    /// Copy the number on top to a local.
    fn store_number(&mut self, kind: Kind, slot: u16, to: u32) {
        let float = kind == Kind::Float;
        match (self.pin(slot), self.stack[self.index(0)].1) {
            (Some((false, pin)), Loc::Const(bits)) => self.asm.imm(pin.reg, bits as i64),
            (Some((_, pin)), Loc::Home) => {
                let word = bytes(self.home(self.index(0)));
                if float {
                    self.asm.fload(pin.reg, word);
                } else {
                    self.asm.load(pin.reg, word);
                }
            }
            (Some((_, pin)), _) if float => {
                let r = self.float(0);
                self.asm.fmov(pin.reg, r);
            }
            (Some((_, pin)), _) => {
                let r = self.int(0);
                self.asm.mov(pin.reg, r);
            }
            (None, Loc::Const(bits)) => {
                self.asm.imm(A::S0, bits as i64);
                self.asm.store(A::S0, bytes(to));
            }
            (None, _) if float => {
                let r = self.float(0);
                self.asm.fstore(r, bytes(to));
            }
            (None, _) => {
                let r = self.int(0);
                self.asm.store(r, bytes(to));
            }
        }
    }

    fn dup(&mut self) {
        let Some(&(kind, loc)) = self.stack.last() else {
            return;
        };
        if matches!(loc, Loc::Const(_) | Loc::Local(_)) {
            self.stack.push((kind, loc));
        } else if kind.is_array() {
            let from = self.array(0);
            let to = self.home(self.stack.len());
            self.helper(Helper::Share(kind), &[Arg::Address(from), Arg::Address(to)]);
            self.stack.push((kind, Loc::Home));
        } else if kind == Kind::Float {
            let from = self.float(0);
            let to = self.result(kind);
            self.asm.fmov(to, from);
        } else if kind == Kind::Null {
            self.stack.push((kind, Loc::Const(0)));
        } else {
            let from = self.int(0);
            let to = self.result(kind);
            self.asm.mov(to, from);
        }
    }

    fn to_float(&mut self, depth: usize) {
        let index = self.index(depth);
        if let Some(n) = self.constant(depth) {
            self.stack[index] = (Kind::Float, Loc::Const((n as f64).to_bits()));
            return;
        }
        let from = self.int(depth);
        let to = self.free_reg(true);
        self.asm.to_float(to, from);
        self.stack[index] = (Kind::Float, Loc::FloatReg(to));
    }

    fn to_int(&mut self, depth: usize) {
        let index = self.index(depth);
        if let Some(bits) = self.constant(depth) {
            let n = f64::from_bits(bits as u64) as i64;
            self.stack[index] = (Kind::Int, Loc::Const(n as u64));
            return;
        }
        let from = self.float(depth);
        let to = self.free_reg(false);
        let (label, back) = (self.asm.code().label(), self.asm.code().label());
        let at = self.snapshot();
        self.asm.to_int(to, from, label);
        self.asm.code().bind(back);
        self.cold.push(Cold::ToInt {
            label,
            back,
            at,
            to,
            from,
        });
        self.stack[index] = (Kind::Int, Loc::Reg(to));
    }

    fn truth(&mut self, depth: usize) {
        let index = self.index(depth);
        let known = match (self.stack[index].0, self.constant(depth)) {
            (Kind::Null, _) => Some(false),
            // Every float counts as true, zero included.
            (Kind::Float, _) => Some(true),
            (_, constant) => constant.map(|n| n != 0),
        };
        if let Some(known) = known {
            self.stack[index] = (Kind::Bool, Loc::Const(u64::from(known)));
            return;
        }
        let a = self.int(depth);
        let to = self.free_reg(false);
        self.asm.cmp_imm(a, 0);
        self.asm.set_if(Cond::Ne, to);
        self.stack[index] = (Kind::Bool, Loc::Reg(to));
    }

    fn int_op(&mut self, op: IntOp) {
        let kind = self.stack[self.index(0)].0;
        if let Some(imm) = self.constant(0) {
            let a = self.int(1);
            self.drop_entries(2);
            let to = self.result(kind);
            return self.asm.int_imm(op, to, a, imm);
        }
        let commutes = matches!(
            op,
            IntOp::Add | IntOp::Mul | IntOp::And | IntOp::Or | IntOp::Xor
        );
        if commutes && let Some(imm) = self.constant(1) {
            let b = self.int(0);
            self.drop_entries(2);
            let to = self.result(kind);
            return self.asm.int_imm(op, to, b, imm);
        }
        let (a, b) = (self.int(1), self.int(0));
        self.drop_entries(2);
        let to = self.result(kind);
        self.asm.int(op, to, a, b);
    }

    fn divide(&mut self, rem: bool) {
        if let Some(by) = self.constant(0).filter(|by| *by != 0) {
            let a = self.int(1);
            self.drop_entries(2);
            let to = self.result(Kind::Int);
            return self.asm.divide_imm(rem, to, a, by);
        }
        let (a, b) = (self.int(1), self.int(0));
        let exit = self.exit();
        self.asm.jump_zero(b, true, exit);
        self.drop_entries(2);
        let to = self.result(Kind::Int);
        self.asm.divide(rem, to, a, b);
    }

    fn int_unary(&mut self, emit: fn(&mut A, u8, u8)) {
        let a = self.int(0);
        self.drop_entries(1);
        let to = self.result(Kind::Int);
        emit(&mut self.asm, to, a);
    }

    fn float_unary(&mut self, emit: fn(&mut A, u8, u8)) {
        let a = self.float(0);
        self.drop_entries(1);
        let to = self.result(Kind::Float);
        emit(&mut self.asm, to, a);
    }

    /// A function of one or two numbers whose result is a float. `f` comes first.
    fn math(&mut self, helper: Helper, f: Option<usize>, args: usize) {
        self.settle_registers();
        let f = f.map(|f| Arg::Imm(f as u64));
        let values = (0..args).rev().map(|depth| self.arg(depth));
        let args_and_f: Vec<_> = f.into_iter().chain(values).collect();
        self.helper(helper, &args_and_f);
        self.drop_entries(args);
        let to = self.result(Kind::Float);
        self.asm.float_from_bits(to, A::RESULT);
    }

    /// Compare the two topmost integers.
    fn compare_ints(&mut self) {
        let a = self.int(1);
        match self.constant(0) {
            Some(imm) => self.asm.cmp_imm(a, imm),
            None => {
                let b = self.int(0);
                self.asm.cmp(a, b);
            }
        }
    }

    fn compare_branch(&mut self, cond: Cond, float: bool, to: u32, when: bool, close: bool) {
        if float {
            let (a, b) = (self.float(1), self.float(0));
            self.drop_entries(2);
            let way = self.way(to, close);
            return self.asm.jump_float(cond, a, b, when, way);
        }
        self.compare_ints();
        self.drop_entries(2);
        let cond = match (when, cond) {
            (true, cond) => cond,
            (false, Cond::Eq) => Cond::Ne,
            (false, Cond::Ne) => Cond::Eq,
            (false, Cond::Lt) => Cond::Ge,
            (false, Cond::Ge) => Cond::Lt,
            (false, Cond::Gt) => Cond::Le,
            (false, Cond::Le) => Cond::Gt,
        };
        let way = self.way(to, close);
        self.asm.jump_if(cond, way);
    }

    fn branch(&mut self, to: u32, when: bool, close: bool) {
        if let Some(known) = self.constant(0) {
            self.drop_entries(1);
            if (known != 0) == when {
                let way = self.way(to, close);
                self.asm.jump(way);
            }
            return;
        }
        let a = self.int(0);
        self.drop_entries(1);
        let way = self.way(to, close);
        self.asm.jump_zero(a, !when, way);
    }

    /// Go to an exit unless the index at `depth` is below the length of the array at `word`. The
    /// index is in the register that this returns.
    fn check_bounds(&mut self, depth: usize, word: u32) -> u8 {
        let index = self.int(depth);
        let exit = self.exit();
        self.asm.load(A::S0, bytes(word) + LEN);
        self.asm.cmp(index, A::S0);
        self.asm.jump_not_below(exit);
        index
    }

    /// Load the element at `index` of the array at `word`.
    fn load_element(&mut self, kind: Kind, to: u8, word: u32, index: u8) {
        self.asm.load(A::S0, bytes(word) + DATA);
        if kind == Kind::Float {
            self.asm.felement(to, A::S0, index);
        } else {
            self.asm.element(to, A::S0, index);
        }
    }

    fn element(&mut self) {
        let (array, loc) = self.stack[self.index(1)];
        let kind = array.element();
        let word = self.array(1);
        let index = self.check_bounds(0, word);
        if let Loc::Local(_) = loc {
            self.drop_entries(2);
            let to = self.result(kind);
            return self.load_element(kind, to, word, index);
        }
        // The array goes away with this. The helper leaves the frame alone, so the element waits
        // in the place of the index.
        self.asm.load(A::S0, bytes(word) + DATA);
        self.asm.element(A::S0, A::S0, index);
        self.drop_entries(1);
        self.finish_array(kind);
    }

    /// Replace the array on top by the number in `S0`, and drop the array if it was only there.
    fn finish_array(&mut self, kind: Kind) {
        let (array, loc) = self.stack[self.index(0)];
        if let Loc::Local(_) = loc {
            self.drop_entries(1);
        } else {
            let word = self.array(0);
            // Keep the number on the C side of the frame, in the context, during the call.
            self.asm.ctx_store(A::S0, ctx::INT);
            self.drop_entries(1);
            self.drop_array(array, word);
            self.asm.ctx_load(A::S0, ctx::INT);
        }
        let to = self.result(kind);
        if kind == Kind::Float {
            self.asm.float_from_bits(to, A::S0);
        } else {
            self.asm.mov(to, A::S0);
        }
    }

    fn element_of(&mut self, array: u16, index: u16) {
        let kind = match self.slot(array) {
            Slot::Is(kind) => kind.element(),
            _ => Kind::Int,
        };
        let word = self.word_of(array);
        self.stack.push((Kind::Int, Loc::Local(index)));
        // The VM starts this op over without the index.
        let index = self.int(0);
        self.stack.pop();
        let exit = self.exit();
        self.asm.load(A::S0, bytes(word) + LEN);
        self.asm.cmp(index, A::S0);
        self.asm.jump_not_below(exit);
        let to = self.result(kind);
        self.load_element(kind, to, word, index);
    }

    /// Make sure that the array at `depth` belongs to the stack, not to a local.
    fn own_entry(&mut self, depth: usize) {
        let index = self.index(depth);
        if let Loc::Local(_) = self.stack[index].1 {
            self.settle_entry(index);
        }
    }

    fn set_element(&mut self) {
        self.own_entry(2);
        let (kind, _) = self.stack[self.index(2)];
        let word = self.array(2);
        let float = kind.has_floats();
        let value = if float { self.float(0) } else { self.int(0) };
        let index = self.check_bounds(1, word);
        let (label, back) = (self.asm.code().label(), self.asm.code().label());
        self.asm.load(A::S0, bytes(word) + UNIQUE);
        self.asm.jump_zero(A::S0, true, label);
        self.asm.code().bind(back);
        let at = self.snapshot();
        self.cold.push(Cold::Own {
            label,
            back,
            at,
            kind,
            words: word,
        });
        self.asm.load(A::S0, bytes(word) + DATA);
        if float {
            self.asm.set_felement(value, A::S0, index);
        } else {
            self.asm.set_element(value, A::S0, index);
        }
        self.drop_entries(2);
    }

    fn new_array(&mut self) {
        self.settle_registers();
        let kind = match self.stack[self.index(0)].0 {
            Kind::Float => Kind::Floats,
            _ => Kind::Ints,
        };
        let home = self.home(self.index(1));
        let args = [self.arg(1), self.arg(0), Arg::Address(home)];
        self.helper(Helper::New(kind), &args);
        let exit = self.exit();
        self.asm.jump_zero(A::RESULT, false, exit);
        self.drop_entries(2);
        self.stack.push((kind, Loc::Home));
    }

    fn assert_eq(&mut self) {
        if self.stack[self.index(0)].0 == Kind::Float {
            let (a, b) = (self.float(1), self.float(0));
            let exit = self.exit();
            self.asm.jump_float(Cond::Eq, a, b, false, exit);
        } else {
            self.compare_ints();
            let exit = self.exit();
            self.asm.jump_if(Cond::Ne, exit);
        }
        self.asm.ctx_add(ctx::ASSERTS, 1);
        self.drop_entries(2);
        self.stack.push((Kind::Bool, Loc::Const(1)));
    }

    // --- Calls --------------------------------------------------------------------------

    fn call(&mut self, callee: Callee, args: usize, back: Option<u16>) {
        let compiled;
        let (layout, ret) = match callee {
            Callee::Here(id) => (&self.layouts[id], self.unit.versions[id].ret.as_ref()),
            Callee::Done(id) => {
                compiled = (self.done)(id);
                (&compiled.layout, Some(&compiled.ret))
            }
        };
        let ret = ret.expect("only functions that return are called");
        let pairs = back.and_then(|id| self.chunk.mut_writebacks.get(usize::from(id)));
        let pairs = pairs.map_or(&[][..], Vec::as_slice);
        let frame = self.layout.words;
        let crowded = self.exit_as(true);
        self.asm.ctx_take(ctx::DEPTH_LEFT, crowded);

        let first = self.stack.len() - args;
        // What stays on the stack must survive in the frame. Another name for a local will do
        // for an array, unless the call replaces that local.
        for index in 0..first {
            let (kind, loc) = self.stack[index];
            match loc {
                Loc::Const(_) => {}
                Loc::Local(slot) | Loc::Moved(slot)
                    if kind.is_array() && !pairs.iter().any(|(s, _)| *s == slot) => {}
                _ => self.settle_entry(index),
            }
        }
        // Arrays that a local keeps are shared first, because that takes a helper.
        for param in 0..args {
            let (kind, loc) = self.stack[first + param];
            let to = frame + layout.local(param);
            if let (true, Loc::Local(slot)) = (kind.is_array(), loc) {
                let from = self.word_of(slot);
                self.helper(Helper::Share(kind), &[Arg::Address(from), Arg::Address(to)]);
            }
        }
        for param in 0..args {
            let (kind, loc) = self.stack[first + param];
            let to = frame + layout.local(param);
            match (kind, loc) {
                (Kind::Null, _) => {}
                (kind, Loc::Local(_)) if kind.is_array() => {}
                (kind, _) if kind.is_array() => {
                    let from = self.array(args - 1 - param);
                    self.copy_words(from, to, ARRAY_WORDS);
                }
                (_, _) => match self.arg(args - 1 - param) {
                    Arg::Imm(bits) => {
                        self.asm.imm(A::S0, bits as i64);
                        self.asm.store(A::S0, bytes(to));
                    }
                    Arg::Reg(r) => self.asm.store(r, bytes(to)),
                    Arg::FloatReg(r) => self.asm.fstore(r, bytes(to)),
                    Arg::Word(from) | Arg::Address(from) => self.copy_words(from, to, 1),
                },
            }
        }
        self.drop_entries(args);

        // The callee uses the same registers for its own locals.
        let after = self.pc + 1;
        let mut locals = self.locals.clone();
        let mut kept = Vec::new();
        for (slot, float, pin) in self.pinned() {
            let of_loop = usize::from(slot) >= self.v.body.locals;
            if of_loop || self.v.body.is_live(after, slot.into()) {
                self.save_pin(slot, float, pin);
                kept.push((slot, float, pin));
            } else {
                locals[usize::from(slot)] = Slot::Dead;
            }
        }
        let site = self.site(Some(back), false, locals.clone());
        self.locals = locals;

        self.asm.shift_frame(bytes(frame) as i32);
        match callee {
            Callee::Here(id) => self.asm.call(self.entries[id]),
            Callee::Done(id) => self.asm.call_address((self.done)(id).address),
        }
        self.asm.shift_frame(-(bytes(frame) as i32));
        let label = self.asm.code().label();
        self.asm.jump_gave_up(label);
        self.cold.push(Cold::Unwind { label, site });
        self.asm.ctx_add(ctx::DEPTH_LEFT, 1);
        for (slot, float, pin) in kept {
            self.load_pin(slot, float, pin);
        }

        if !ret.params.is_empty() {
            // What follows may call a helper, so the result may not go into a local yet.
            self.hint = None;
        }
        match ret.kind {
            Kind::Null => self.stack.push((Kind::Null, Loc::Const(0))),
            Kind::Float => {
                let to = self.result(Kind::Float);
                self.asm.fmov(to, A::FLOAT_RESULT);
            }
            Kind::Int | Kind::Bool => {
                let to = self.result(ret.kind);
                self.asm.mov(to, A::RESULT);
            }
            Kind::Ints | Kind::Floats | Kind::FloatList => {
                let home = self.home(self.stack.len());
                for i in 0..ARRAY_WORDS as u32 {
                    self.asm.ctx_load(A::S0, ctx::ARRAY + bytes(i));
                    self.asm.store(A::S0, bytes(home + i));
                }
                self.stack.push((ret.kind, Loc::Home));
            }
        }
        self.write_back(pairs, ret, frame, layout);
    }

    /// Move parameters out of the frame of a function that has returned.
    fn write_back(&mut self, pairs: &[(u16, u16)], ret: &Ret, frame: u32, layout: &Layout) {
        for (param, kind) in &ret.params {
            let from = frame + layout.local(usize::from(*param));
            let Some((slot, _)) = pairs.iter().find(|(_, p)| p == param) else {
                // This caller does not want it.
                if kind.is_array() {
                    self.drop_array(*kind, from);
                }
                continue;
            };
            if let Slot::Is(old) = self.slot(*slot)
                && old.is_array()
            {
                let word = self.word_of(*slot);
                self.set_slot(*slot, Slot::Dead);
                self.drop_array(old, word);
            }
            let to = self.word_of(*slot);
            match (kind, self.pin(*slot)) {
                (Kind::Null, _) => {}
                (_, Some((true, pin))) => self.asm.fload(pin.reg, bytes(from)),
                (_, Some((false, pin))) => self.asm.load(pin.reg, bytes(from)),
                (_, None) => {
                    let words = if kind.is_array() { ARRAY_WORDS } else { 1 };
                    self.copy_words(from, to, words);
                }
            }
            self.set_slot(*slot, Slot::Is(*kind));
        }
    }

    fn ret(&mut self) {
        let returned = self.v.ret.as_ref().map_or(&[][..], |ret| &ret.params);
        let is_returned = |slot: u16| returned.iter().any(|(param, _)| *param == slot);
        let (kind, loc) = self.stack[self.index(0)];
        if kind.is_array() {
            if let Loc::Local(slot) = loc {
                let shared = self.slot(slot) != Slot::Is(kind)
                    || self.stack.iter().filter(|(_, l)| *l == loc).count() > 1;
                if shared || is_returned(slot) {
                    let index = self.index(0);
                    self.settle_entry(index);
                } else {
                    // The local is not needed any more.
                    self.set_slot(slot, Slot::Dead);
                }
            }
            let word = self.array(0);
            for i in 0..ARRAY_WORDS as u32 {
                self.asm.load(A::S0, bytes(word + i));
                self.asm.ctx_store(A::S0, ctx::ARRAY + bytes(i));
            }
        } else {
            // Nothing below may disturb it.
            let index = self.index(0);
            if !matches!(loc, Loc::Const(_)) {
                self.settle_entry(index);
            }
        }
        let result = (kind, self.stack[self.index(0)].1, self.home(self.index(0)));
        self.drop_entries(1);
        while !self.stack.is_empty() {
            self.pop();
        }
        for slot in 0..self.locals.len() as u16 {
            if let Slot::Is(array) = self.slot(slot)
                && array.is_array()
                && !is_returned(slot)
            {
                let word = self.word_of(slot);
                self.set_slot(slot, Slot::Dead);
                self.drop_array(array, word);
            }
        }
        for (slot, float, pin) in self.pinned() {
            if is_returned(slot) {
                self.save_pin(slot, float, pin);
            }
        }
        match result {
            (Kind::Null | Kind::Ints | Kind::Floats | Kind::FloatList, ..) => {}
            (Kind::Float, Loc::Const(bits), _) => {
                self.asm.imm(A::S0, bits as i64);
                self.asm.float_from_bits(A::FLOAT_RESULT, A::S0);
            }
            (_, Loc::Const(bits), _) => self.asm.imm(A::RESULT, bits as i64),
            (Kind::Float, _, home) => self.asm.fload(A::FLOAT_RESULT, bytes(home)),
            (_, _, home) => self.asm.load(A::RESULT, bytes(home)),
        }
        self.asm.leave(true);
    }
}
