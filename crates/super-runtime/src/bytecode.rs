//! Compact bytecode for the register-pinned VM.
//!
//! Includes fused superinstructions produced by [`crate::opt`] peephole passes.

use crate::value::Value;
use std::collections::HashMap;
use std::sync::Arc;
use super_core::{Held, SourceFile, SymId};

#[derive(Clone, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum Op {
    LoadConst(u32),
    LoadLocal(u16),
    /// `LoadLocal` that leaves nothing behind. Only [`crate::moves`] writes it, for the VM.
    TakeLocal(u16),
    /// `LoadLocal; GetField` that leaves nothing in the field. Same origin.
    TakeField(u16, SymId),
    /// `LoadGlobal` right before the global is replaced; nothing stays behind. Same origin.
    TakeGlobal(SymId),
    /// `LoadGlobal; GetField` right before that field is replaced. Same origin.
    TakeGlobalField(SymId, SymId),
    /// Move the value at `places[_]` out. Only [`crate::places`] writes these three, for the VM.
    PlaceTake(u32),
    /// Pop a value and store it at `places[_]`. The second number says how many operands the op
    /// takes, the indexes on the stack included.
    PlaceSet(u32, u8),
    /// `IterSetIt`, with the array stored at `places[_]`.
    PlaceSetIt(u32),
    StoreLocal(u16),
    /// The variable in this slot goes out of scope: release what it holds. Only written for
    /// variables that may hold a value whose type declares `Drop`; see [`crate::drops`].
    Release(u16),
    /// First op of a `drop` method. Pushes whether the value in slot 0 is still to be dropped,
    /// and notes that it has been.
    BeginDrop,
    /// Register move: `dst = src`. Identity `Move(r,r)` is stripped by peephole.
    Move(u16, u16),
    LoadGlobal(SymId),
    StoreGlobal(SymId),
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    /// An integer becomes a float; anything else stays as it is.
    ToFloat,
    /// Stop unless the value is of this type; an integer becomes a float where one is declared.
    /// With the flag, `none` and errors pass too.
    Hold(Held, bool),
    Not,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    OrLog,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    BitNot,
    /// `acc = acc + imm` (top of stack).
    AddImm(i64),
    SubImm(i64),
    MulImm(i64),
    Jump(u32),
    JumpIfFalse(u32),
    JumpIfTrue(u32),
    /// Pop `b`, pop `a`; jump if `a < b`.
    JumpIfLt(u32),
    JumpIfGe(u32),
    JumpIfEq(u32),
    JumpIfNe(u32),
    Call(u16, u8), // func index, arity
    /// Like `Call`, but writes mutated `@` params back to caller locals on return.
    /// `(func, arity, wb_id)` — `chunk.mut_writebacks[wb_id]` is
    /// `[(caller_slot, param_idx), …]` copied from the callee frame.
    CallMut(u16, u8, u16),
    /// Push a bare function value (`Value::Func`) for later `CallValue`.
    MakeFn(u16),
    /// Pop `n` capture values (by-value), push `Value::Closure { fn_idx, env }`.
    MakeClosure(u16, u8),
    /// Pop `arity` args then a `Func`/`Closure` callable; invoke it.
    CallValue(u8),
    CallHost(SymId, u8),
    Return,
    Pop,
    Dup,
    MakeArray(u32),
    MakeMap(u32),
    MakeStruct(Option<SymId>, u16),
    /// Tagged sum / enum value: stack has `n_fields` (key, value) pairs like MakeStruct.
    MakeSum {
        name: SymId,
        variant: SymId,
        tag: u32,
        n_fields: u16,
    },
    /// Pop a sum value; push `true` if its tag equals `tag`.
    IsVariant(u32),
    /// Pop a sum (or int) value; push its discriminant as i64.
    SumTag,
    GetField(SymId),
    SetField(SymId),
    IndexGet,
    IndexSet,
    /// Bounds-check-elided index ops (proved `0 <= i < len`).
    LoadSliceUnchecked,
    StoreSliceUnchecked,
    MakeRange,
    IterBegin,
    IterNext(u32), // jump if done
    /// Pop the current iterator (for `break` out of `for`).
    IterPop,
    /// Increment local counter, compare to limit local, jump to body while in range.
    /// Stack-neutral. `LoopStep { counter, limit, body }`.
    LoopStep {
        counter: u16,
        limit: u16,
        body: u32,
    },
    PushIt,
    PushIndex,
    /// Pop value; write into the current `for` element (`iter.items[index-1]`).
    /// Leaves the (possibly COW-updated) array on the stack for local write-back.
    IterSetIt,
    OrElse,
    /// Push `true` if top-of-stack is none/null/error (does not pop).
    IsAbsent,
    /// Push `true` if top-of-stack is a function (does not pop).
    IsFn,
    Fail,
    /// Unrecoverable abort — message already on the stack (or default).
    Panic,
    AssertEq,
    // `#invariant` and `#decreases`, in the code for `super verify` only.
    /// In front of what a loop says about its rounds.
    ClaimBegin,
    /// Until `LookEnd`, code runs that only `super verify` runs. It may change nothing that the
    /// rest of the program could see.
    LookBegin,
    LookEnd,
    /// Pop a condition that holds in every round; the constant says how it is written.
    Invariant(u32),
    /// Pop an integer that becomes less with every round.
    Decreases,
    /// After it. The verifier goes back from here to the first of several, to evaluate them for
    /// any round.
    ClaimEnd(u32),
    Print,
    Nop,
    Halt,
    // --- Structured concurrency / channels / shared ---
    ScopeEnter,
    ScopeExit,
    /// Push a task handle; body is a compiled thunk function index.
    Spawn(u16),
    Await,
    ChanNew,
    ChanSend,
    /// Send without waiting: false when the channel is full or closed.
    ChanTrySend,
    ChanRecv,
    ChanClose,
    ChanTryRecv,
    SharedNew,
    SharedLoad,
    SharedAdd,
    /// Push duration nanos from Int/Float top-of-stack + unit tag (0=ms,1=us,2=s).
    MakeDuration(u8),
    /// Parallel each: top is collection; body between ParEachBegin and jump target.
    ParEachBegin(u32),
    /// Select multiplex: number of arms follows as packed metadata in consts — simplified:
    /// stack layout [arm0_kind, arm0_val, ...] then SelectWhen(n) leaves (index, value).
    SelectWhen(u8),
}

impl Op {
    /// How many operands the op takes from the stack, and how many it leaves.
    pub fn stack_effect(&self) -> (usize, usize) {
        match self {
            Op::LoadConst(_)
            | Op::LoadLocal(_)
            | Op::TakeLocal(_)
            | Op::TakeField(..)
            | Op::TakeGlobal(_)
            | Op::TakeGlobalField(..)
            | Op::PlaceTake(_)
            | Op::LoadGlobal(_)
            | Op::Dup
            | Op::IsAbsent
            | Op::IsFn
            | Op::PushIt
            | Op::PushIndex
            | Op::BeginDrop
            | Op::MakeFn(_)
            | Op::Spawn(_) => (0, 1),
            Op::StoreLocal(_)
            | Op::StoreGlobal(_)
            | Op::Pop
            | Op::JumpIfFalse(_)
            | Op::JumpIfTrue(_)
            | Op::IterBegin
            | Op::PlaceSetIt(_)
            | Op::Return
            | Op::Invariant(_)
            | Op::Decreases
            | Op::Panic => (1, 0),
            Op::JumpIfLt(_) | Op::JumpIfGe(_) | Op::JumpIfEq(_) | Op::JumpIfNe(_) => (2, 0),
            Op::Neg
            | Op::ToFloat
            | Op::Hold(..)
            | Op::Not
            | Op::BitNot
            | Op::AddImm(_)
            | Op::SubImm(_)
            | Op::MulImm(_)
            | Op::IsVariant(_)
            | Op::SumTag
            | Op::GetField(_)
            | Op::IterSetIt
            | Op::OrElse
            | Op::Fail
            | Op::Print
            | Op::Await
            | Op::ChanNew
            | Op::ChanRecv
            | Op::ChanClose
            | Op::ChanTryRecv
            | Op::SharedNew
            | Op::SharedLoad
            | Op::MakeDuration(_)
            | Op::ParEachBegin(_) => (1, 1),
            Op::Add
            | Op::Sub
            | Op::Mul
            | Op::Div
            | Op::Rem
            | Op::Eq
            | Op::Ne
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge
            | Op::And
            | Op::OrLog
            | Op::BitAnd
            | Op::BitOr
            | Op::BitXor
            | Op::Shl
            | Op::Shr
            | Op::UShr
            | Op::SetField(_)
            | Op::IndexGet
            | Op::LoadSliceUnchecked
            | Op::MakeRange
            | Op::AssertEq
            | Op::ChanSend
            | Op::ChanTrySend
            | Op::SharedAdd => (2, 1),
            Op::IndexSet | Op::StoreSliceUnchecked => (3, 1),
            Op::PlaceSet(_, popped) => (usize::from(*popped), 0),
            Op::MakeArray(n) => (*n as usize, 1),
            Op::MakeMap(n) => (*n as usize * 2, 1),
            Op::MakeStruct(_, n) | Op::MakeSum { n_fields: n, .. } => (usize::from(*n) * 2, 1),
            Op::SelectWhen(n) => (usize::from(*n) * 2, 1),
            Op::Call(_, arity)
            | Op::CallMut(_, arity, _)
            | Op::CallHost(_, arity)
            | Op::MakeClosure(_, arity) => (usize::from(*arity), 1),
            Op::CallValue(arity) => (usize::from(*arity) + 1, 1),
            Op::Move(..)
            | Op::Release(_)
            | Op::Jump(_)
            | Op::IterNext(_)
            | Op::IterPop
            | Op::LoopStep { .. }
            | Op::ClaimBegin
            | Op::ClaimEnd(_)
            | Op::LookBegin
            | Op::LookEnd
            | Op::Nop
            | Op::Halt
            | Op::ScopeEnter
            | Op::ScopeExit => (0, 0),
        }
    }

    /// The position in the code that the op holds, if it holds one.
    pub(crate) fn jump_target_mut(&mut self) -> Option<&mut u32> {
        match self {
            Op::Jump(t)
            | Op::JumpIfFalse(t)
            | Op::JumpIfTrue(t)
            | Op::JumpIfLt(t)
            | Op::JumpIfGe(t)
            | Op::JumpIfEq(t)
            | Op::JumpIfNe(t)
            | Op::IterNext(t)
            | Op::ParEachBegin(t)
            | Op::ClaimEnd(t)
            | Op::LoopStep { body: t, .. } => Some(t),
            _ => None,
        }
    }

    /// Where the op may jump, if it may.
    pub fn jump_target(&self) -> Option<u32> {
        match self {
            Op::Jump(t)
            | Op::JumpIfFalse(t)
            | Op::JumpIfTrue(t)
            | Op::JumpIfLt(t)
            | Op::JumpIfGe(t)
            | Op::JumpIfEq(t)
            | Op::JumpIfNe(t)
            | Op::IterNext(t)
            | Op::ClaimEnd(t)
            | Op::LoopStep { body: t, .. } => Some(*t),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Chunk {
    pub ops: Vec<Op>,
    pub consts: Vec<Value>,
    pub functions: Vec<FunctionChunk>,
    pub tests: Vec<TestChunk>,
    /// Optional optimizer annotations for `super disasm`.
    pub opt_notes: Vec<OptNote>,
    /// Writeback lists for [`Op::CallMut`]: `(caller_local_slot, callee_param_idx)`.
    pub mut_writebacks: Vec<Vec<(u16, u16)>>,
    /// Bytecode PC → escape birth region for MakeMap/MakeStruct/MakeSum
    /// (`1` = request arena Stay, `2` = durable Promote/Conservative).
    /// Absent → runtime Auto (arena while a request is active).
    pub escape_birth: Vec<(u32, u8)>,
    /// Calls that name no function, method or intrinsic.
    pub unresolved: Vec<(SymId, super_core::Span)>,
    /// Every `host.…` call site, and whether the source has it: the parser makes one of `[0; 4]`.
    pub host_calls: Vec<(SymId, super_core::Span, bool)>,
    /// Where a failing `#assert` prints what it knows; like that of a panic, no use of the console.
    #[serde(skip)]
    pub reports: Vec<u32>,
    /// The fields of every struct type, in the order of their declarations.
    #[serde(skip)]
    pub declared_fields: Vec<DeclaredField>,
    /// Stores into lists, and calls that get one with `@`, where the checker does not know what
    /// numbers the list holds.
    #[serde(skip)]
    pub open_stores: Vec<u32>,
    /// Files read by `embed`.
    #[serde(skip)]
    pub embeds: Vec<std::path::PathBuf>,
    /// Functions with `#uses(…)`, and the services in it.
    #[serde(skip)]
    pub uses: Vec<(u16, super_frontend::services::Services)>,
    /// `(first pc, source)` runs in ascending pc order; see [`Chunk::span_at`].
    pub spans: Vec<(u32, super_core::Span)>,
    /// Source recorded for the ops pushed next.
    pub cur_span: super_core::Span,
    /// Empty unless the program makes values whose type declares `Drop`.
    pub drops: Drops,
    /// Where [`Op::PlaceSet`] and its kind write. Made when the VM loads the program.
    #[serde(skip)]
    pub places: Vec<crate::places::Place>,
    /// The sources that `spans` point into, when the program may outlive them.
    #[serde(skip)]
    pub sources: Arc<HashMap<u32, SourceFile>>,
    /// What the code of each function amounts to, for [`crate::reload`].
    #[serde(skip)]
    pub prints: Vec<u64>,
}

/// What releasing values takes in a program that has values with a `drop` method.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Drops {
    pub kinds: Vec<Arc<DropKind>>,
    /// Whether code outside of functions handles such values.
    pub top_level: bool,
    /// Module-level names that may hold such a value.
    pub globals: Vec<SymId>,
}

/// A struct, or one variant of a sum type, that declares `Drop` or holds something that does.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DropKind {
    pub name: SymId,
    pub label: String,
    /// Position and name of the variant.
    pub variant: Option<(u32, String)>,
    /// Its `drop` method.
    pub function: Option<u16>,
    /// The fields in the order of their declaration, which is the order of their release.
    pub fields: Vec<String>,
}

impl Drops {
    /// The entry for what a literal of `name` makes, or of its variant `tag`.
    pub fn kind(&self, name: SymId, tag: Option<u32>) -> Option<&Arc<DropKind>> {
        let same =
            |k: &&Arc<DropKind>| k.name == name && k.variant.as_ref().map(|(tag, _)| *tag) == tag;
        self.kinds.iter().find(same)
    }
}

/// Entry of a function whose code is in an older chunk; see [`crate::reload`].
pub(crate) const ELSEWHERE: u32 = u32::MAX;

/// Human-readable optimizer breadcrumbs attached to a bytecode index.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct OptNote {
    pub at: u32,
    pub kind: OptNoteKind,
    pub detail: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum OptNoteKind {
    Folded,
    DeadBranch,
    Sroa,
    BoundsCheckElim,
    Fused,
    RegRecycle,
    /// A language trait selected a direct method instead of the builtin witness.
    TraitDispatch,
}

/// What the declaration of a struct says about one field.
#[derive(Clone, Copy, Debug)]
pub struct DeclaredField {
    pub owner: SymId,
    pub name: SymId,
    /// What it holds if that is a number, a `bool` or a text.
    pub held: Option<Held>,
    pub class: CTag,
}

/// Static C value class of a parameter / local / return slot, derived from the
/// `TypedModule` (declared types) and refined by the AOT emitter's flow analysis.
///
/// `Dyn` means "no static type known" — the C emitter keeps such code on the boxed
/// `SuperVal` path unless whole-program monomorphization can prove a concrete tag.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum CTag {
    #[default]
    Dyn,
    I64,
    F64,
    Bool,
    Str,
    ArrI64,
    ArrF64,
    /// A list of numbers of fewer bits.
    ArrNum(super_core::Num),
    /// `void` / `()` — functions that only produce `null`.
    Unit,
}

impl CTag {
    /// `true` for tags that lower to a plain C scalar (`int64_t` / `double` / `bool`).
    pub fn is_scalar(self) -> bool {
        matches!(self, CTag::I64 | CTag::F64 | CTag::Bool)
    }

    /// `true` for dense array tags (`T *restrict` + length in unboxed C).
    pub fn is_array(self) -> bool {
        matches!(self, CTag::ArrI64 | CTag::ArrF64 | CTag::ArrNum(_))
    }

    /// Short stable mnemonic used by `super disasm` and tests.
    pub fn name(self) -> &'static str {
        match self {
            CTag::Dyn => "dyn",
            CTag::I64 => "i64",
            CTag::F64 => "f64",
            CTag::Bool => "bool",
            CTag::Str => "str",
            CTag::ArrI64 => "arr_i64",
            CTag::ArrF64 => "arr_f64",
            CTag::ArrNum(num) => match num {
                super_core::Num::I8 => "arr_i8",
                super_core::Num::I16 => "arr_i16",
                super_core::Num::I32 => "arr_i32",
                super_core::Num::U8 => "arr_u8",
                super_core::Num::U16 => "arr_u16",
                super_core::Num::U32 => "arr_u32",
                super_core::Num::F32 => "arr_f32",
            },
            CTag::Unit => "unit",
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FunctionChunk {
    /// Short name (`new`, `advance`). Methods from different types may share it.
    pub name: SymId,
    /// Owning type for nested methods (`App`); `None` for free functions.
    pub owner: Option<SymId>,
    pub arity: u8,
    pub local_count: u16,
    pub entry: u32,
    pub param_names: Vec<SymId>,
    /// Per-param `@` mutability (downward borrow); parallel to `param_names`.
    pub mut_params: Vec<bool>,
    /// `//# inline` / `=>` body — emit `always_inline` in C17 AOT.
    pub always_inline: bool,
    /// Live intervals `[start_op, end_op)` per local slot (for disasm).
    pub live_intervals: Vec<(u32, u32)>,
    /// Declared C value class per parameter (parallel to `param_names`); `Dyn` when untyped.
    pub param_tags: Vec<CTag>,
    /// Parameters declared as a list of lists of numbers of fewer bits.
    pub row_params: Vec<u16>,
    /// Declared C value class per local slot (`local_count` entries once compiled).
    /// Parameter slots mirror `param_tags`; other slots are `Dyn` unless the binding
    /// carried an explicit type annotation.
    pub local_tags: Vec<CTag>,
    /// Declared return class (`Dyn` when the source left it to inference).
    pub ret_tag: CTag,
    /// Whether a value with a `drop` method may pass through the function.
    pub drops: bool,
    /// For the body of a `spawn` in such a function: the slots that it reads of its parent.
    pub captures: Option<Vec<u16>>,
}

impl FunctionChunk {
    /// Chunk with no type metadata — every tag is [`CTag::Dyn`] (synthetic thunks, tests).
    pub fn untyped(
        name: SymId,
        owner: Option<SymId>,
        arity: u8,
        local_count: u16,
        entry: u32,
    ) -> Self {
        Self {
            name,
            owner,
            arity,
            local_count,
            entry,
            param_names: Vec::new(),
            mut_params: Vec::new(),
            always_inline: false,
            live_intervals: Vec::new(),
            param_tags: Vec::new(),
            row_params: Vec::new(),
            local_tags: Vec::new(),
            ret_tag: CTag::Dyn,
            drops: false,
            captures: None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TestChunk {
    pub name: SymId,
    pub entry: u32,
}

impl Chunk {
    pub fn push(&mut self, op: Op) -> u32 {
        let i = self.ops.len() as u32;
        if self.spans.last().is_none_or(|(_, s)| *s != self.cur_span) {
            self.spans.push((i, self.cur_span));
        }
        self.ops.push(op);
        i
    }

    /// Source of the op at `pc`, when it came from the program text.
    pub fn span_at(&self, pc: usize) -> Option<super_core::Span> {
        let run = self.spans.partition_point(|(at, _)| *at as usize <= pc);
        let (_, span) = self.spans.get(run.checked_sub(1)?)?;
        (*span != super_core::Span::default()).then_some(*span)
    }

    /// Whether this is a version of a program whose code can be replaced while it runs.
    pub(crate) fn is_live(&self) -> bool {
        !self.prints.is_empty()
    }

    /// The function whose code contains `pc`.
    pub(crate) fn function_at(&self, pc: usize) -> Option<usize> {
        let entries = self.functions.iter().map(|f| f.entry as usize).enumerate();
        let before = entries.filter(|(_, entry)| *entry <= pc);
        Some(before.max_by_key(|(_, entry)| *entry)?.0)
    }

    pub fn add_const(&mut self, v: Value) -> u32 {
        let i = self.consts.len() as u32;
        self.consts.push(v);
        i
    }

    pub fn note(&mut self, at: u32, kind: OptNoteKind, detail: impl Into<String>) {
        self.opt_notes.push(OptNote {
            at,
            kind,
            detail: detail.into(),
        });
    }

    pub fn patch_jump(&mut self, at: u32, target: u32) {
        if let Some(t) = self.ops[at as usize].jump_target_mut() {
            *t = target;
        }
    }
}
