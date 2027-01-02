//! Whole-program monomorphizing lowering of Super bytecode to **unboxed C23**.
//!
//! Instead of interpreting a `SuperVal locals[]` / `stack[512]` frame, every function is
//! lowered *per concrete argument signature* ("instance") with a flow-sensitive abstract
//! interpreter over the bytecode:
//!
//! * scalars become `int64_t` / `double` / `bool` C locals, strings `const char *`;
//! * dense arrays become `T *` + length pairs (`T *restrict` for `@` borrows) with
//!   bounds-checked inline loads/stores (or raw indexing for BCE-proven `*Unchecked` ops);
//! * `@` scalar parameters become `T *restrict` out-parameters;
//! * flat value structs become `typedef struct sup_s{id}_t` C values (shape inferred from
//!   `MakeStruct` sites): `GetField` / `SetField` are `.member` loads / stores, structs pass
//!   and return by value, and `@` struct parameters are `T *restrict` copy-in / write-back;
//! * non-escaping `[v; N]` literals become C stack arrays (`T a[N]`); all other memory is an
//!   owned block: the variable that holds it releases it when it is overwritten or left, and
//!   hands it over on return (docs/MEMORY_MODEL.md);
//! * `for`/`par` range and array loops become real C `for` loops, with
//!   given to several threads when a body is provably race-free
//!   (affine disjoint stores, private scalars, `+` reductions);
//! * module-level constants fold into C literals; mutable globals become typed statics.
//!
//! Anything the analysis cannot prove monomorphic (heterogeneous values, sum types, growable
//! boxed arrays, error values, …) is left on the boxed `SuperVal` path: the caller of such a
//! function gets a boxed value (`Dyn`), and so does every variable that value may end up in.

use super::boxed::{Analysis, TypedMarks, hold_call};
use super::ownership::{Flat, Marks};
use super::places::{Place, Root, Step};
use super::share::MARK;
use crate::bytecode::{CTag, Chunk, DeclaredField, Op};
use crate::value::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;
use super_core::{Held, Interner, Num};

type Res<T> = Result<T, String>;

const UNKNOWN_ROOT: u32 = u32::MAX;
const ALLOC_ROOT: u32 = 1 << 20;
const GLOBAL_ROOT: u32 = 1 << 24;
const STACK_ARRAY_LIMIT_BYTES: usize = 16 * 1024;
/// Large stdlib-using `main` bodies (data-pipeline / crypto suites) need more than a
/// handful of join-widen rounds before the abstract state stabilizes. 16 was
/// enough for microbenchmarks but forced a boxed stack-VM fallback on real
/// programs — raise the ceiling; monotone joins still terminate earlier.
const MAX_PASSES: usize = 128;
const MAX_ROUNDS: usize = 96;
const AUTO_PAR_MIN_TRIP: i64 = 32_768;
/// A function that gives itself a function value around the one it got would have no end of classes.
const MAX_FUNCTION_DEPTH: usize = 6;
/// Where a general value came from that is an element of another one.
const PART_OF: &str = "[]";

// ---------------------------------------------------------------------------------------
// Types, constants, affine forms
// ---------------------------------------------------------------------------------------

/// Abstract value class tracked by the lowering (the lattice is flat with `I64 ⊔ F64 = F64`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub(super) enum Ty {
    /// No information yet (unassigned / pending callee result).
    #[default]
    Bot,
    I64,
    F64,
    Bool,
    Str,
    ArrI64,
    ArrF64,
    ArrStr,
    /// Dense `bool` array (`bool *` + length).
    ArrBool,
    /// Dense numbers of fewer bits, as in `[u8]`. Reading widens to `i64` or `f64`; storing tests
    /// that the number fits, or rounds an `f32`.
    ArrN(Num),
    /// What `host.sys_bytes_new` and the like give, stored as a `[u8]` is. It calls itself bytes until
    /// a place that is declared `[u8]` takes it. `false`: some ways here have been through such a place.
    Bytes(bool),
    /// Growable array of such arrays.
    ArrRows(Num),
    /// Growable array of dense `i64` arrays (`sup_ai_t` = pointer + length pairs).
    ArrAI,
    /// Growable array of dense `f64` arrays (`sup_af_t` = pointer + length pairs).
    ArrAF,
    /// Growable array of flat value structs (`sup_s{id}_t *` + length).
    ArrStruct(u32),
    /// The statically-empty `[]` literal: element class not yet known. It owns no C
    /// variables; the first `push` (or a merge with a typed array) fixes the class.
    ArrEmpty,
    /// A list of lists that are all still empty, stored as `ArrAI` is. The first number in one of
    /// them, or a merge with a typed list of lists, fixes the class.
    ArrEmpties,
    Unit,
    Range,
    /// Flat value struct `sup_s{id}_t`; the shape lives in [`Plan::structs`].
    Struct(u32),
    /// Result of a boxed call kept as a `SuperVal` C variable: it can be passed to boxed
    /// code, probed by `or` / `or err`, printed, and is unboxed where it meets a typed value.
    Dyn,
    /// A value or `none`, with a flag next to the value: see [`State::there`].
    Opt(Part),
    /// Conflicting / dynamic — any use forces the boxed fallback.
    Top,
}

/// What may be missing in a [`Ty::Opt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Part {
    I64,
    F64,
    Bool,
    Str,
    Struct(u32),
}

impl Part {
    fn of(ty: Ty) -> Option<Part> {
        match ty {
            Ty::I64 => Some(Part::I64),
            Ty::F64 => Some(Part::F64),
            Ty::Bool => Some(Part::Bool),
            Ty::Str => Some(Part::Str),
            Ty::Struct(id) => Some(Part::Struct(id)),
            _ => None,
        }
    }
    fn ty(self) -> Ty {
        match self {
            Part::I64 => Ty::I64,
            Part::F64 => Ty::F64,
            Part::Bool => Ty::Bool,
            Part::Str => Ty::Str,
            Part::Struct(id) => Ty::Struct(id),
        }
    }
    /// The end of the names that are about such an optional value.
    fn name(self) -> Cow<'static, str> {
        match self {
            Part::Struct(id) => Cow::Owned(format!("oS{id}")),
            part => Cow::Borrowed(match part.ty() {
                Ty::I64 => "oi",
                Ty::F64 => "of",
                Ty::Bool => "ob",
                _ => "os",
            }),
        }
    }
}

impl Ty {
    fn join(self, o: Ty) -> Ty {
        use Ty::*;
        match (self, o) {
            (Bot, x) | (x, Bot) => x,
            (a, b) if a == b => a,
            (ArrEmpty, a) | (a, ArrEmpty) if a.is_arr() => a,
            (ArrEmpties, a) | (a, ArrEmpties) if a.is_nested_arr() => a,
            (Bytes(_), Bytes(_) | BYTES) | (BYTES, Bytes(_)) => Bytes(false),
            (Opt(part), t) | (t, Opt(part)) if t == Unit || t == part.ty() => Opt(part),
            // Nothing is known about a boxed value, so the other side gets boxed too.
            (Dyn, t) | (t, Dyn) if t.has_boxed_form() => Dyn,
            _ => Top,
        }
    }
    /// Classes that have a boxed form (`SuperVal`).
    fn has_boxed_form(self) -> bool {
        matches!(self, Ty::Unit | Ty::Range | Ty::Opt(_)) || self != Ty::Dyn && self.is_field()
    }
    /// Classes that have nothing in common become a general value.
    fn join_any(self, o: Ty) -> Ty {
        match self.join(o) {
            Ty::Top if self.has_boxed_form() && o.has_boxed_form() => Ty::Dyn,
            ty => ty,
        }
    }
    /// The class of a place that holds values of both classes. `read`: somebody looks at it, so
    /// it is worth making a general value.
    fn join_read(self, o: Ty, read: impl Fn() -> bool) -> Ty {
        let part = match (self, o) {
            (Ty::Unit, ty) | (ty, Ty::Unit) => Part::of(ty),
            _ => None,
        };
        match (self.join(o), part) {
            (Ty::Top, Some(part)) if read() => Ty::Opt(part),
            (Ty::Top, _) if self.has_boxed_form() && o.has_boxed_form() && read() => Ty::Dyn,
            (ty, _) => ty,
        }
    }
    fn is_scalar(self) -> bool {
        matches!(self, Ty::I64 | Ty::F64 | Ty::Bool)
    }
    fn is_arr(self) -> bool {
        matches!(
            self,
            Ty::ArrI64
                | Ty::ArrF64
                | Ty::ArrStr
                | Ty::ArrBool
                | Ty::ArrN(_)
                | Ty::Bytes(_)
                | Ty::ArrRows(_)
                | Ty::ArrAI
                | Ty::ArrAF
                | Ty::ArrEmpties
                | Ty::ArrStruct(_)
        )
    }
    /// The struct that the value is, or a list of it.
    fn struct_id(self) -> Option<u32> {
        match self {
            Ty::Struct(id) | Ty::ArrStruct(id) | Ty::Opt(Part::Struct(id)) => Some(id),
            _ => None,
        }
    }
    /// Arrays of dense arrays, stored as inline (pointer, length) element pairs.
    fn is_nested_arr(self) -> bool {
        matches!(
            self,
            Ty::ArrAI | Ty::ArrAF | Ty::ArrEmpties | Ty::ArrRows(_)
        )
    }
    /// Arrays a `for` walks element by element (`it` is a scalar, string or struct value).
    fn is_iter_arr(self) -> bool {
        self.is_flat_arr() || self.is_nested_arr() || matches!(self, Ty::ArrStruct(_))
    }
    /// Dense arrays whose elements are scalars / strings (loopable, storable by index).
    fn is_flat_arr(self) -> bool {
        matches!(
            self,
            Ty::ArrI64 | Ty::ArrF64 | Ty::ArrStr | Ty::ArrBool | Ty::ArrN(_) | Ty::Bytes(_)
        )
    }
    /// Lists of whole numbers that `low_bytes` reads as bytes.
    fn is_whole(self) -> bool {
        self == Ty::ArrI64 || self.is_bytes()
    }
    fn is_bytes(self) -> bool {
        self.narrow() == Some(Num::U8)
    }
    /// What a list of numbers of fewer bits stores.
    fn narrow(self) -> Option<Num> {
        match self {
            Ty::ArrN(num) => Some(num),
            Ty::Bytes(_) => Some(Num::U8),
            _ => None,
        }
    }
    /// Operand classes that participate in arithmetic.
    fn is_num(self) -> bool {
        self.is_scalar()
    }
    fn suffix(self) -> &'static str {
        match self {
            Ty::I64 => "i",
            Ty::F64 => "f",
            Ty::Bool => "b",
            Ty::Str => "s",
            Ty::ArrI64 => "ai",
            Ty::ArrF64 => "af",
            Ty::ArrStr => "as",
            Ty::ArrBool => "ab",
            Ty::ArrN(num) => list_name(num),
            Ty::Bytes(_) => list_name(Num::U8),
            Ty::ArrRows(num) => &rows_name(num)[4..],
            Ty::ArrAI | Ty::ArrEmpties => "aa",
            Ty::ArrAF => "aaf",
            Ty::Range => "r",
            Ty::Dyn => "d",
            _ => "x",
        }
    }
    fn is_struct(self) -> bool {
        matches!(self, Ty::Struct(_))
    }
    /// Value classes stored inline in a C struct field (`T name;`, arrays as ptr + len).
    /// A still-empty `[]` field owns no C members until a push / store widens it.
    fn is_field(self) -> bool {
        self.is_scalar()
            || self == Ty::Str
            || self.is_arr()
            || self.is_struct()
            || matches!(self, Ty::ArrEmpty | Ty::Dyn | Ty::Opt(_))
    }
    /// The struct that the value has in it, if it has one.
    fn inner_struct(self) -> Option<u32> {
        match self {
            Ty::Struct(id) | Ty::Opt(Part::Struct(id)) => Some(id),
            _ => None,
        }
    }
    /// Can an element of this list be replaced by a value of class `val`?
    fn stores(self, val: Ty) -> bool {
        match (self.elem(), val) {
            (Some(Ty::F64), Ty::I64) => true,
            (Some(elem), val) if elem.is_arr() => val.is_arr() || val == Ty::ArrEmpty,
            (Some(Ty::ArrEmpty), val) => {
                val == Ty::ArrEmpty || Ty::grow_of(val).is_some_and(Ty::is_nested_arr)
            }
            (elem, val) => elem == Some(val),
        }
    }
    /// The class of a field that holds values of both classes: a general value where they differ.
    /// `Unit` is a field that is always `none`.
    fn join_field(self, o: Ty) -> Ty {
        if let (Ty::Unit, ty) | (ty, Ty::Unit) = (self, o) {
            return match ty {
                Ty::Unit | Ty::Opt(_) => ty,
                ty if ty.is_field() => Part::of(ty).map_or(Ty::Dyn, Ty::Opt),
                _ => Ty::Top,
            };
        }
        if (self == Ty::Dyn || o == Ty::Dyn) && self.is_field() && o.is_field() {
            return Ty::Dyn;
        }
        match self.join(o) {
            Ty::Top if self.is_field() && o.is_field() => Ty::Dyn,
            ty => ty,
        }
    }
    fn cty(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Ty::I64 | Ty::Range => "int64_t ",
            Ty::F64 => "double ",
            Ty::Bool => "bool ",
            Ty::Str => "const char *",
            Ty::ArrI64 => "int64_t *",
            Ty::ArrF64 => "double *",
            Ty::ArrStr => "const char **",
            Ty::ArrBool => "bool *",
            Ty::ArrN(num) => return Cow::Owned(format!("{} *", c_num(num))),
            Ty::Bytes(_) => "uint8_t *",
            Ty::ArrRows(num) => return Cow::Owned(format!("{}_t *", rows_name(num))),
            Ty::ArrAI | Ty::ArrEmpties => "sup_ai_t *",
            Ty::ArrAF => "sup_af_t *",
            Ty::ArrStruct(id) => return Cow::Owned(format!("{} *", struct_c_name(id))),
            Ty::Struct(id) => return Cow::Owned(format!("{} ", struct_c_name(id))),
            Ty::Opt(part) => return Cow::Owned(format!("sup_{}_t ", part.name())),
            Ty::Dyn => "SuperVal ",
            _ => "void ",
        })
    }
    fn zero(self) -> &'static str {
        match self {
            Ty::F64 => "0.0",
            Ty::Dyn => "SUPER_NULL",
            Ty::Bool => "false",
            t if t == Ty::Str || t.is_arr() => "nullptr",
            Ty::Struct(_) | Ty::Opt(_) => "{}",
            _ => "0",
        }
    }
    /// `zero` where C wants an expression, as in an assignment; `{}` only initializes.
    fn zero_expr(self) -> Cow<'static, str> {
        match self {
            Ty::Struct(_) | Ty::Opt(_) => Cow::Owned(format!("({}){{}}", self.cty().trim_end())),
            t => Cow::Borrowed(t.zero()),
        }
    }
    fn elem(self) -> Option<Ty> {
        match self {
            Ty::ArrI64 => Some(Ty::I64),
            Ty::ArrF64 => Some(Ty::F64),
            Ty::ArrStr => Some(Ty::Str),
            Ty::ArrBool => Some(Ty::Bool),
            Ty::ArrN(num) => Some(computed(num)),
            Ty::Bytes(_) => Some(Ty::I64),
            Ty::ArrRows(num) => Some(Ty::ArrN(num)),
            Ty::ArrAI => Some(Ty::ArrI64),
            Ty::ArrAF => Some(Ty::ArrF64),
            Ty::ArrEmpties => Some(Ty::ArrEmpty),
            Ty::ArrStruct(id) => Some(Ty::Struct(id)),
            _ => None,
        }
    }
    /// C element type of a growable array (no trailing space).
    fn c_elem(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Ty::ArrI64 => "int64_t",
            Ty::ArrF64 => "double",
            Ty::ArrStr => "const char *",
            Ty::ArrBool => "bool",
            Ty::ArrN(num) => c_num(num),
            Ty::Bytes(_) => c_num(Num::U8),
            Ty::ArrRows(num) => return Cow::Owned(format!("{}_t", rows_name(num))),
            Ty::ArrStruct(id) => return Cow::Owned(struct_c_name(id)),
            Ty::ArrAF => "sup_af_t",
            _ => "sup_ai_t",
        })
    }
    /// Growable array class that holds `elem` values (`push` target for `[]`).
    fn grow_of(elem: Ty) -> Option<Ty> {
        match elem {
            Ty::ArrI64 => Some(Ty::ArrAI),
            Ty::ArrF64 => Some(Ty::ArrAF),
            Ty::ArrN(num) => Some(Ty::ArrRows(num)),
            Ty::ArrEmpty => Some(Ty::ArrEmpties),
            e => Ty::arr_of(e),
        }
    }
    fn arr_of(elem: Ty) -> Option<Ty> {
        match elem {
            Ty::I64 => Some(Ty::ArrI64),
            Ty::F64 => Some(Ty::ArrF64),
            Ty::Str => Some(Ty::ArrStr),
            Ty::Bool => Some(Ty::ArrBool),
            Ty::Struct(id) => Some(Ty::ArrStruct(id)),
            _ => None,
        }
    }
    fn from_tag(t: CTag) -> Option<Ty> {
        match t {
            CTag::I64 => Some(Ty::I64),
            CTag::F64 => Some(Ty::F64),
            CTag::Bool => Some(Ty::Bool),
            CTag::Str => Some(Ty::Str),
            CTag::ArrI64 => Some(Ty::ArrI64),
            CTag::ArrF64 => Some(Ty::ArrF64),
            CTag::ArrNum(num) => Some(Ty::ArrN(num)),
            CTag::Unit => Some(Ty::Unit),
            CTag::Dyn => None,
        }
    }
    /// Class that has a C representation (variables / parameters).
    fn has_repr(self) -> bool {
        !matches!(self, Ty::Unit | Ty::Bot | Ty::Top | Ty::ArrEmpty)
    }
}

/// The variables that a function lends with `@`, or stores a changed field or element of.
fn changed_slots(chunk: &Chunk, code: std::ops::Range<usize>) -> HashSet<u16> {
    let mut slots = HashSet::new();
    for pc in code.clone() {
        match &chunk.ops[pc] {
            Op::CallMut(_, _, wb) => {
                let lent = chunk.mut_writebacks.get(*wb as usize);
                slots.extend(lent.into_iter().flatten().map(|(slot, _)| *slot));
            }
            Op::StoreLocal(slot) => {
                let before = chunk.ops[code.start..pc].iter().rev();
                let stored = before.clone().find(|op| !matches!(op, Op::Dup));
                if matches!(
                    stored,
                    Some(Op::SetField(_) | Op::IndexSet | Op::StoreSliceUnchecked)
                ) {
                    slots.insert(*slot);
                }
            }
            _ => {}
        }
    }
    slots
}

/// The `bool` that is true where `v` is false.
fn negated(v: &V) -> V {
    let mut not = V::new(Ty::Bool, format!("(!{})", v.a));
    not.deps.clone_from(&v.deps);
    not.tells = v.tells.as_deref().map(|told| {
        Rc::new(Tells {
            yes: told.no.clone(),
            no: told.yes.clone(),
        })
    });
    not
}

/// What `a && b` or `a || b` tells.
fn both_tell(a: &V, b: &V, and: bool) -> Option<Rc<Tells>> {
    let none = Tells::default();
    if a.tells.is_none() && b.tells.is_none() {
        return None;
    }
    let (a, b) = (a.tells.as_deref(), b.tells.as_deref());
    let (a, b) = (a.unwrap_or(&none), b.unwrap_or(&none));
    let any = |a: &BTreeSet<u16>, b: &BTreeSet<u16>| a.union(b).copied().collect();
    let all = |a: &BTreeSet<u16>, b: &BTreeSet<u16>| a.intersection(b).copied().collect();
    Some(Rc::new(match and {
        true => Tells {
            yes: any(&a.yes, &b.yes),
            no: all(&a.no, &b.no),
        },
        false => Tells {
            yes: all(&a.yes, &b.yes),
            no: any(&a.no, &b.no),
        },
    }))
}

/// The class of a list of numbers whose shape is `shape`; see [`crate::shapes`].
fn shape_class(shape: &str) -> Option<Ty> {
    let mut signs = shape.chars();
    let (outer, inner) = (signs.next()?, signs.next()?);
    match (outer, inner, signs.next()) {
        ('[', 'i', None) => Some(Ty::ArrI64),
        ('[', 'f', None) => Some(Ty::ArrF64),
        ('[', sign, None) => Num::of_sign(sign).map(Ty::ArrN),
        ('[', '[', Some(sign)) if signs.next().is_none() => Num::of_sign(sign).map(Ty::ArrRows),
        _ => None,
    }
}

/// The class that numbers of this width are computed with.
fn computed(num: Num) -> Ty {
    match num {
        Num::F32 => Ty::F64,
        _ => Ty::I64,
    }
}

fn c_num(num: Num) -> &'static str {
    match num {
        Num::I8 => "int8_t",
        Num::I16 => "int16_t",
        Num::I32 => "int32_t",
        Num::U8 => "uint8_t",
        Num::U16 => "uint16_t",
        Num::U32 => "uint32_t",
        Num::F32 => "float",
    }
}

fn list_name(num: Num) -> &'static str {
    match num {
        Num::I8 => "ai8",
        Num::I16 => "ai16",
        Num::I32 => "ai32",
        Num::U8 => "au8",
        Num::U16 => "au16",
        Num::U32 => "au32",
        Num::F32 => "af32",
    }
}

fn rows_name(num: Num) -> &'static str {
    match num {
        Num::I8 => "sup_aai8",
        Num::I16 => "sup_aai16",
        Num::I32 => "sup_aai32",
        Num::U8 => "sup_aau8",
        Num::U16 => "sup_aau16",
        Num::U32 => "sup_aau32",
        Num::F32 => "sup_aaf32",
    }
}

/// `e`, of the class [`computed`], as it is stored: tested or rounded.
fn stored(num: Num, e: &str) -> String {
    match num {
        Num::F32 => format!("(float)({e})"),
        _ => format!("sup_fit_{}({e})", num.name()),
    }
}

const BYTES: Ty = Ty::ArrN(Num::U8);

/// Compile-time constant (tracked through locals, globals and arithmetic).
#[derive(Clone, Copy, Debug)]
enum Cst {
    I(i64),
    F(f64),
    B(bool),
}

fn same_cst(a: Option<Cst>, b: Option<Cst>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Cst::I(x)), Some(Cst::I(y))) => x == y,
        (Some(Cst::F(x)), Some(Cst::F(y))) => x.to_bits() == y.to_bits(),
        (Some(Cst::B(x)), Some(Cst::B(y))) => x == y,
        _ => false,
    }
}

impl Cst {
    fn ty(self) -> Ty {
        match self {
            Cst::I(_) => Ty::I64,
            Cst::F(_) => Ty::F64,
            Cst::B(_) => Ty::Bool,
        }
    }
    fn lit(self) -> String {
        match self {
            Cst::I(n) => lit_i(n),
            Cst::F(f) => lit_f(f),
            Cst::B(b) => (if b { "true" } else { "false" }).to_string(),
        }
    }
    fn as_f(self) -> f64 {
        match self {
            Cst::I(n) => n as f64,
            Cst::F(f) => f,
            Cst::B(b) => b as i64 as f64,
        }
    }
    fn as_i(self) -> i64 {
        match self {
            Cst::I(n) => n,
            Cst::F(f) => f as i64,
            Cst::B(b) => b as i64,
        }
    }
}

/// Placeholder for the value-less `return` of a `fail` / `none` path; the instance's return
/// class is only final after the pass loop, so [`lower_inst`] substitutes [`absent_return`].
const FAIL_RET: &str = "/*@FAILRET@*/";

/// Return-class join for instances: `none` (`Unit`) beside a value class keeps the value
/// class and marks the instance optional (`T?`). Module code keeps the plain lattice.
fn ret_join(a: Ty, b: Ty, optional_ok: bool) -> (Ty, bool) {
    match (a, b) {
        (Ty::Unit, t) | (t, Ty::Unit) if optional_ok && t.has_repr() && t != Ty::Range => (t, true),
        _ if optional_ok => (a.join_any(b), false),
        _ => (a.join(b), false),
    }
}

/// `return` of a placeholder value for class `ret` (the caller reads `sup_err_msg` first).
fn absent_return(ret: Ty) -> String {
    match ret {
        t if t.is_arr() => "{ *ret_len = 0; return nullptr; }".into(),
        Ty::Str => "return SUP_LIT(\"\");".into(),
        Ty::Struct(id) => format!("return ({}){{}};", struct_c_name(id)),
        t if t.has_repr() && t != Ty::Range => format!("return {};", t.zero()),
        _ => "return;".into(),
    }
}

fn lit_i(n: i64) -> String {
    if n == i64::MIN {
        "(-9223372036854775807LL-1)".into()
    } else if n < 0 {
        format!("({n}LL)")
    } else {
        format!("{n}LL")
    }
}

fn lit_f(f: f64) -> String {
    if f.is_nan() {
        "NAN".into()
    } else if f.is_infinite() {
        if f > 0.0 {
            "INFINITY".into()
        } else {
            "(-INFINITY)".into()
        }
    } else {
        let s = format!("{f:?}");
        if f.is_sign_negative() {
            format!("({s})")
        } else {
            s
        }
    }
}

/// Affine form `Σ coef·loopvar(region) + off` used to prove disjoint per-iteration stores.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Lin {
    terms: Vec<(u32, i64)>,
    off: i64,
}

impl Lin {
    fn constant(k: i64) -> Lin {
        Lin {
            terms: vec![],
            off: k,
        }
    }
    fn var(region: u32) -> Lin {
        Lin {
            terms: vec![(region, 1)],
            off: 0,
        }
    }
    fn add(&self, o: &Lin, sign: i64) -> Lin {
        let mut terms = self.terms.clone();
        for &(r, c) in &o.terms {
            let c = c.wrapping_mul(sign);
            if let Some(t) = terms.iter_mut().find(|t| t.0 == r) {
                t.1 = t.1.wrapping_add(c);
            } else {
                terms.push((r, c));
            }
        }
        terms.retain(|t| t.1 != 0);
        terms.sort_unstable();
        Lin {
            terms,
            off: self.off.wrapping_add(o.off.wrapping_mul(sign)),
        }
    }
    fn scale(&self, k: i64) -> Lin {
        let mut terms: Vec<(u32, i64)> = self
            .terms
            .iter()
            .map(|&(r, c)| (r, c.wrapping_mul(k)))
            .collect();
        terms.retain(|t| t.1 != 0);
        Lin {
            terms,
            off: self.off.wrapping_mul(k),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Abstract values and flow state
// ---------------------------------------------------------------------------------------

/// Listed in [`V::deps`] of expressions that read a struct array element.
const ELEM_DEP: u16 = u16::MAX;

/// One abstract stack value: a C expression plus what we statically know about it.
#[derive(Clone, Debug)]
struct V {
    ty: Ty,
    /// Scalar / string expression, array pointer expression, or range lower bound.
    a: String,
    /// Array length expression, or range upper bound.
    b: String,
    cst: Option<Cst>,
    /// Local slots whose C variables this (lazy) expression reads, and [`ELEM_DEP`].
    deps: Vec<u16>,
    lin: Option<Lin>,
    /// `Some(s)` when the expression is `local[s] + e` with `e` independent of `s`.
    rmw: Option<u16>,
    /// Alias class of an array value.
    root: u32,
    /// Capacity expression of a *freshly grown, exclusively owned* array (`push` result).
    /// Empty means "no spare capacity" (capacity == length), which is always safe.
    c: String,
    /// Constant-pool index when this value is a string literal. Survives spills and merges
    /// (where both arrivals agree), so struct-literal keys stay known across `if` values.
    sconst: Option<u32>,
    /// Result of a fallible (`T!`) / optional (`T?`) unboxed call: the C `const char *`
    /// holding the captured `sup_err_msg` (`nullptr` = present, `sup_none_msg` = `none`).
    ferr: String,
    /// The captured status may be `none` (not only a `fail` message).
    fnone: bool,
    /// It may be a `fail` message.
    ffails: bool,
    /// What a `bool` says about optional variables.
    tells: Option<Rc<Tells>>,
    /// Constant `IsAbsent` / `__is_err` / `__is_a` outcome: the following branch folds.
    probe: bool,
    /// Base of an [`append_run`] on this local slot: the read did not disown its buffer.
    app: Option<u16>,
    /// Array result straight from a call to this unboxed instance.
    from_call: Option<usize>,
    /// When set, this `Str` is `chr(code)` — append can grow one ASCII byte without a temp.
    chr_code: Option<String>,
    /// `a` is a C array-element lvalue (`p[i]`) — SetField stores through it (peer `|*b|`).
    elem_lv: bool,
    /// C pointer expr of the struct field this array was loaded from (`w.bodies`); survives
    /// StoreLocal so a no-op write-back after in-place element mutation can be elided.
    arr_field: String,
    /// Where the value is a part of a variable, or the variable itself.
    place: Option<Rc<Place>>,
    /// The value as an index of a place.
    step: Option<Step>,
}

impl V {
    fn new(ty: Ty, a: impl Into<String>) -> V {
        V {
            ty,
            a: a.into(),
            b: String::new(),
            cst: None,
            deps: Vec::new(),
            lin: None,
            rmw: None,
            root: 0,
            c: String::new(),
            sconst: None,
            ferr: String::new(),
            fnone: false,
            ffails: false,
            tells: None,
            probe: false,
            app: None,
            from_call: None,
            chr_code: None,
            elem_lv: false,
            arr_field: String::new(),
            place: None,
            step: None,
        }
    }
    /// The statically-empty array literal.
    fn empty_arr() -> V {
        let mut v = V::new(Ty::ArrEmpty, "nullptr");
        v.b = "0LL".into();
        v
    }
    fn unit() -> V {
        V::new(Ty::Unit, "")
    }
    fn bot() -> V {
        V::new(Ty::Bot, "")
    }
    fn top() -> V {
        V::new(Ty::Top, "")
    }
    fn from_cst(c: Cst) -> V {
        let mut v = V::new(c.ty(), c.lit());
        v.cst = Some(c);
        v
    }
    fn arr(ty: Ty, ptr: impl Into<String>, len: impl Into<String>, root: u32) -> V {
        let mut v = V::new(ty, ptr);
        v.b = len.into();
        v.root = root;
        v
    }
}

fn lin_of(v: &V) -> Option<Lin> {
    if v.ty != Ty::I64 {
        return None;
    }
    if let Some(l) = &v.lin {
        return Some(l.clone());
    }
    match v.cst {
        Some(Cst::I(k)) => Some(Lin::constant(k)),
        _ => None,
    }
}

fn merge_deps(a: &[u16], b: &[u16]) -> Vec<u16> {
    let mut d = a.to_vec();
    for x in b {
        if !d.contains(x) {
            d.push(*x);
        }
    }
    d
}

/// What a general value is made as.
#[derive(Clone, Copy)]
enum General {
    Map,
    /// Without a type of its own.
    Record,
    /// The sum type, the case, and its tag.
    Sum(super_core::SymId, super_core::SymId, u32),
}

/// `none` where a function of general code says what is wrong with it.
fn absent_as_general(v: V) -> V {
    match v.ty {
        Ty::Unit => V::new(Ty::Dyn, "SUPER_NULL"),
        _ => v,
    }
}

/// The variables that have a value where a `bool` is true, and where it is false.
#[derive(Clone, Debug, Default, PartialEq)]
struct Tells {
    yes: BTreeSet<u16>,
    no: BTreeSet<u16>,
}

#[derive(Clone, Debug, PartialEq)]
enum IterKind {
    Range {
        lo_cst: Option<i64>,
        hi_cst: Option<i64>,
    },
    Arr(Ty),
    /// A general value, walked by the functions of general code.
    Dyn,
}

#[derive(Clone, Debug, PartialEq)]
struct IterTy {
    head: usize,
    kind: IterKind,
}

/// Merge iterator stacks at a CFG join. Soft empty-array walks (ArrEmpty → Range)
/// may upgrade to a real array iterator on a later analysis pass.
fn join_iters(a: &[IterTy], b: &[IterTy]) -> Res<Vec<IterTy>> {
    if a == b {
        return Ok(a.to_vec());
    }
    if a.len() != b.len() {
        return Err("iterator nesting mismatch at merge".into());
    }
    let mut out = Vec::with_capacity(a.len());
    for (x, y) in a.iter().zip(b) {
        if x.head != y.head {
            return Err("iterator nesting mismatch at merge".into());
        }
        let kind = match (&x.kind, &y.kind) {
            (k1, k2) if k1 == k2 => k1.clone(),
            // Nothing was known yet about what the loop goes through.
            (IterKind::Arr(Ty::ArrEmpty), kind) | (kind, IterKind::Arr(Ty::ArrEmpty)) => {
                kind.clone()
            }
            // The same loop, whose list turned out to be a general value.
            (IterKind::Dyn, _) | (_, IterKind::Dyn) => IterKind::Dyn,
            (IterKind::Range { .. }, IterKind::Arr(t))
            | (IterKind::Arr(t), IterKind::Range { .. }) => IterKind::Arr(*t),
            (IterKind::Arr(t1), IterKind::Arr(t2)) => {
                let j = t1.join(*t2);
                if j.is_arr() {
                    IterKind::Arr(j)
                } else {
                    return Err("iterator element class conflict at merge".into());
                }
            }
            (
                IterKind::Range {
                    lo_cst: la,
                    hi_cst: ha,
                },
                IterKind::Range {
                    lo_cst: lb,
                    hi_cst: hb,
                },
            ) => IterKind::Range {
                lo_cst: if la == lb { *la } else { None },
                hi_cst: if ha == hb { *ha } else { None },
            },
        };
        out.push(IterTy { head: x.head, kind });
    }
    Ok(out)
}

/// A struct array element used in place.
#[derive(Clone, Debug, PartialEq)]
struct ElemRef {
    a: String,
    root: u32,
    deps: Vec<u16>,
}

/// Variables that may hold memory. The names are shared: states are copied a lot.
#[derive(Clone, Debug, Default, PartialEq)]
struct Holders(BTreeMap<Rc<str>, Ty>);

impl Holders {
    fn contains_key(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn insert(&mut self, name: impl Into<Rc<str>>, ty: Ty) -> Option<Ty> {
        self.0.insert(name.into(), ty)
    }

    fn remove(&mut self, name: &str) -> Option<Ty> {
        self.0.remove(name)
    }

    fn iter(&self) -> impl Iterator<Item = (&str, Ty)> {
        self.0.iter().map(|(name, ty)| (&**name, *ty))
    }

    /// And those of `other`.
    fn add(&mut self, other: &Self) {
        let new = other
            .0
            .iter()
            .filter(|(name, _)| !self.0.contains_key(*name));
        let new: Vec<_> = new.map(|(name, ty)| (name.clone(), *ty)).collect();
        self.0.extend(new);
    }
}

/// Joinable abstract machine state at a program point.
#[derive(Clone, Debug)]
struct State {
    locals: Vec<Ty>,
    /// Locals that stand for a struct array element (`p[k]`, no variable of their own).
    lelem: Vec<Option<ElemRef>>,
    /// Struct field an array local was loaded from (`l1_S.bodies`), where it is known.
    lfield: BTreeMap<usize, Rc<str>>,
    /// The call whose array result a slot holds (`V::from_call`).
    lcall: Vec<Option<usize>>,
    lcst: Vec<Option<Cst>>,
    llin: Vec<Option<Lin>>,
    lroot: Vec<u32>,
    /// Variables of locals that may hold memory here.
    held: Holders,
    stack: Vec<Ty>,
    /// Per stack slot: string-literal constant index shared by every arrival, if any.
    skey: Vec<Option<u32>>,
    /// Per stack slot: alias class of an array.
    sroot: Vec<u32>,
    iters: Vec<IterTy>,
    /// The locals of a class [`Ty::Opt`] that have a value here.
    there: BTreeSet<u16>,
    /// What the `bool` on top of the stack says about the others.
    tells: Option<Tells>,
}

impl State {
    fn new(nlocals: usize) -> State {
        State {
            locals: vec![Ty::Bot; nlocals],
            lelem: vec![None; nlocals],
            lfield: BTreeMap::new(),
            lcall: vec![None; nlocals],
            lcst: vec![None; nlocals],
            llin: vec![None; nlocals],
            lroot: vec![0; nlocals],
            held: Holders::default(),
            stack: Vec::new(),
            skey: Vec::new(),
            sroot: Vec::new(),
            iters: Vec::new(),
            there: BTreeSet::new(),
            tells: None,
        }
    }

    /// Is a local known to have a value? One that is not assigned has any.
    fn has_value(&self, slot: usize) -> bool {
        match self.locals[slot] {
            Ty::Opt(_) => self.there.contains(&(slot as u16)),
            Ty::Unit => false,
            _ => true,
        }
    }

    /// `read` says whether a local is read from here on, and `dropped` whether the value on top of
    /// the stack is only popped.
    fn join(&self, o: &State, read: impl Fn(usize) -> bool, dropped: bool) -> Res<State> {
        if self.stack.len() != o.stack.len() {
            return Err(format!(
                "stack depth mismatch at merge ({} vs {})",
                self.stack.len(),
                o.stack.len()
            ));
        }
        let joined_iters = join_iters(&self.iters, &o.iters)?;
        let mut r = self.clone();
        r.iters = joined_iters;
        r.lfield.retain(|i, field| {
            o.locals[*i] == Ty::Bot || self.locals[*i] != Ty::Bot && o.lfield.get(i) == Some(field)
        });
        let taken = o.lfield.iter().filter(|(i, _)| self.locals[**i] == Ty::Bot);
        r.lfield.extend(taken.map(|(i, field)| (*i, field.clone())));
        r.held.add(&o.held);
        for i in 0..self.locals.len() {
            let (a, b) = (self.locals[i], o.locals[i]);
            r.locals[i] = a.join_read(b, || read(i));
            if a == Ty::Bot {
                r.lelem[i] = o.lelem[i].clone();
                r.lcall[i] = o.lcall[i];
                r.lcst[i] = o.lcst[i];
                r.llin[i] = o.llin[i].clone();
                r.lroot[i] = o.lroot[i];
            } else if b == Ty::Bot {
                // keep self's facts
            } else {
                if self.lelem[i] != o.lelem[i] {
                    r.lelem[i] = None;
                }
                if self.lcall[i] != o.lcall[i] {
                    r.lcall[i] = None;
                }
                if !same_cst(self.lcst[i], o.lcst[i]) {
                    r.lcst[i] = None;
                }
                if self.llin[i] != o.llin[i] {
                    r.llin[i] = None;
                }
                r.lroot[i] = match (self.locals[i], o.locals[i]) {
                    // No memory belongs to `[]`.
                    (Ty::ArrEmpty, ty) if ty.is_arr() => o.lroot[i],
                    (ty, Ty::ArrEmpty) if ty.is_arr() => self.lroot[i],
                    _ if self.lroot[i] == o.lroot[i] => self.lroot[i],
                    _ => UNKNOWN_ROOT,
                };
            }
        }
        r.there = (0..self.locals.len())
            .filter(|i| matches!(r.locals[*i], Ty::Opt(_)))
            .filter(|i| self.has_value(*i) && o.has_value(*i))
            .map(|i| i as u16)
            .collect();
        let both = |a: &BTreeSet<u16>, b: &BTreeSet<u16>| a.intersection(b).copied().collect();
        r.tells = match (&self.tells, &o.tells) {
            (Some(a), Some(b)) => Some(Tells {
                yes: both(&a.yes, &b.yes),
                no: both(&a.no, &b.no),
            }),
            _ => None,
        };
        for i in 0..self.stack.len() {
            let read = || !dropped || i + 1 < self.stack.len();
            r.stack[i] = self.stack[i].join_read(o.stack[i], read);
            if self.skey.get(i) != o.skey.get(i)
                && let Some(k) = r.skey.get_mut(i)
            {
                *k = None;
            }
            if self.sroot.get(i) != o.sroot.get(i)
                && let Some(root) = r.sroot.get_mut(i)
            {
                *root = UNKNOWN_ROOT;
            }
        }
        Ok(r)
    }

    fn same(&self, o: &State) -> bool {
        self.locals == o.locals
            && self.lelem == o.lelem
            && self.lfield == o.lfield
            && self.lcall == o.lcall
            && self.stack == o.stack
            && self.skey == o.skey
            && self.sroot == o.sroot
            && self.iters == o.iters
            && self.lroot == o.lroot
            && self.held == o.held
            && self.there == o.there
            && self.tells == o.tells
            && self.llin == o.llin
            && self.lcst.iter().zip(&o.lcst).all(|(a, b)| same_cst(*a, *b))
    }
}

// ---------------------------------------------------------------------------------------
// Instances & program-wide facts
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct GInfo {
    ty: Ty,
    cst: Option<Cst>,
    mirrored_store_seen: bool,
}

#[derive(Clone, Debug)]
struct Inst {
    /// `None` = module top-level code.
    fi: Option<usize>,
    params: Vec<Ty>,
    /// `@` lists that get another length or other storage here: the caller's variable itself is
    /// passed, not what is in it.
    replaced: BTreeSet<usize>,
    ret: Ty,
    failed: Option<String>,
    /// Lowered statement text (without declarations / signature).
    body: String,
    decls: String,
    prologue: String,
    callees: BTreeSet<usize>,
    dyn_calls: BTreeSet<usize>,
    saw_bot: bool,
    impure: bool,
    writes_mem: bool,
    /// Holds or releases memory, itself or through a callee.
    /// The result is always the array of this parameter.
    returns_param: Option<usize>,
    counts: bool,
    /// Threads run code that holds and releases memory.
    parallel: bool,
    leaf_pure: bool,
    has_loops: bool,
    nops: usize,
    name: String,
    param_vars: HashSet<String>,
    sig_params: String,
    /// Module top-level forwarded a boxed `+main` (or similar) `SuperVal` as the process exit.
    exit_super_val: bool,
    /// Some path `fail`s: the message is left in `sup_err_msg` for the caller.
    fails: bool,
    /// Some path returns `none` (`T?`): `sup_err_msg = sup_none_msg`.
    nones: bool,
    /// Class of the value on top of the stack after each op.
    pushed: BTreeMap<usize, Ty>,
    /// Parameters of functions that are written in place here, which get lists.
    lists_in_place: BTreeSet<(usize, u16)>,
    needs: Needs,
    /// The time when it was last lowered.
    lowered_at: u64,
    /// What was known then where branches meet.
    states: HashMap<usize, State>,
    /// Nothing says what its `[]` are going to hold: they are general lists.
    general_lists: bool,
}

/// One field of an unboxed value struct.
#[derive(Clone, Debug, PartialEq)]
struct SField {
    /// Super field name (the boxed object key).
    name: String,
    /// C member name (arrays also own the length member `{member}__n`).
    member: String,
    ty: Ty,
    /// The width of a number that is declared with fewer than 64 bits.
    num: Option<Num>,
}

impl SField {
    fn cty(&self) -> Cow<'static, str> {
        match self.num.filter(|num| self.ty == computed(*num)) {
            Some(num) => Cow::Owned(format!("{} ", c_num(num))),
            None => self.ty.cty(),
        }
    }
}

/// What the code of an instance depends on besides its own ops.
#[derive(Clone, Debug, Default)]
struct Needs {
    insts: BTreeSet<usize>,
    structs: BTreeSet<u32>,
    globals: BTreeSet<u32>,
}

/// When each fact last changed, counted in changes.
#[derive(Default)]
struct Clock {
    now: u64,
    insts: Vec<u64>,
    structs: Vec<u64>,
    globals: HashMap<u32, u64>,
}

/// The instances and classes that a plan has found.
struct Found {
    insts: Vec<Inst>,
    keys: HashMap<(Option<usize>, Vec<Ty>), usize>,
    globals: BTreeMap<u32, GInfo>,
    structs: Vec<Rc<SDef>>,
    struct_keys: HashMap<(Option<String>, Vec<String>), u32>,
    empty_reads_zero: bool,
    entries: Vec<usize>,
    general_params: HashMap<(Option<usize>, Vec<Ty>), Vec<Ty>>,
}

/// Shape of a value struct inferred from its `MakeStruct` sites. Field classes widen
/// monotonically (`I64 ⊔ F64 = F64`) across sites; anything else is a conflict.
#[derive(Clone, Debug)]
struct SDef {
    label: Option<String>,
    fields: Vec<SField>,
    /// A function value: this function, which gets the fields before its arguments.
    function: Option<usize>,
}

impl SDef {
    fn field(&self, name: &str) -> Option<&SField> {
        self.fields.iter().find(|f| f.name == name)
    }
}

struct Plan<'a> {
    chunk: &'a Chunk,
    interner: &'a Interner,
    insts: Vec<Inst>,
    keys: HashMap<(Option<usize>, Vec<Ty>), usize>,
    globals: BTreeMap<u32, GInfo>,
    /// What the instance needs that is being lowered.
    needs: Needs,
    clock: Clock,
    /// Instances that want general values for some `@` lists, with the classes they want.
    general_params: HashMap<(Option<usize>, Vec<Ty>), Vec<Ty>>,
    /// See [`crate::moves::global_moves`].
    global_moves: Rc<HashSet<usize>>,
    store_counts: HashMap<u32, usize>,
    banned: HashSet<u32>,
    /// Global SymIds that boxed code reads.
    boxed_reads: HashSet<u32>,
    changed: bool,
    structs: Vec<Rc<SDef>>,
    /// `(label, sorted field names)` → index into `structs`.
    struct_keys: HashMap<(Option<String>, Vec<String>), u32>,
    /// The optional values that the code has.
    options: BTreeSet<Part>,
    /// Set once the fixpoint is otherwise stable: arrays still statically empty (`[]` never
    /// widened anywhere) are always empty at run time, so an index read is out of range and
    /// yields the zero element like every other out-of-range unboxed load.
    empty_reads_zero: bool,
    /// Whole-program ownership facts; `None` while value classes are still being found.
    owners: Option<&'a TypedMarks>,
    analysis: &'a Analysis,
    /// The place of each field in its type, and what it is: see [`Chunk::declared_fields`].
    declared: HashMap<(&'a str, &'a str), (usize, DeclaredField)>,
    /// Instances that general code enters: functions it calls whose signature says all.
    entries: Vec<usize>,
    /// See [`unused_results`].
    unused_results: HashSet<usize>,
}

/// Where the result of the `Return` at `pc` was put into a variable that only the `Return` reads, as
/// `when` does to take what it looked at off the stack.
fn stored_result(chunk: &Chunk, function: usize, pc: usize) -> Option<usize> {
    let Op::LoadLocal(slot) = chunk.ops[pc.checked_sub(1)?] else {
        return None;
    };
    let pops = chunk.ops[..pc - 1].iter().rev();
    let pops = pops.take_while(|op| matches!(op, Op::Pop)).count();
    let at = (pc - 1).checked_sub(pops + 1)?;
    let called = &chunk.functions[function];
    let is_result = at >= called.entry as usize
        && matches!(chunk.ops[at], Op::StoreLocal(stored) if stored == slot)
        && slot >= u16::from(called.arity);
    is_result.then_some(at)
}

/// The `Return`s of functions whose result no caller uses, and where such a result is stored before. `set(@self, v) { self.v = v }` gives all
/// of `self`, which hardly anybody wants.
fn unused_results(chunk: &Chunk) -> HashSet<usize> {
    let top = match chunk.ops.first() {
        Some(Op::Jump(t)) => *t as usize,
        _ => 0,
    };
    let mut starts: Vec<(usize, usize)> = chunk
        .functions
        .iter()
        .zip(0..)
        .map(|(f, i)| (f.entry as usize, i))
        .collect();
    starts.sort_unstable();
    let function_at = |pc: usize| {
        let at = starts.partition_point(|(entry, _)| *entry <= pc);
        at.checked_sub(1).filter(|_| pc < top).map(|k| starts[k].1)
    };
    let mut of: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut calls: Vec<(usize, usize)> = Vec::new();
    let mut used: HashSet<usize> = HashSet::new();
    for (pc, op) in chunk.ops.iter().enumerate() {
        match op {
            Op::Return => {
                if let Some(f) = function_at(pc) {
                    let returns = of.entry(f).or_default();
                    returns.push(pc);
                    returns.extend(stored_result(chunk, f, pc));
                }
            }
            Op::Call(f, _) | Op::CallMut(f, ..) => calls.push((pc, *f as usize)),
            Op::MakeFn(f) | Op::MakeClosure(f, _) | Op::Spawn(f) => _ = used.insert(*f as usize),
            _ => {}
        }
    }
    let of_unused = |used: &HashSet<usize>| -> HashSet<usize> {
        let unused = of.iter().filter(|(f, _)| !used.contains(f));
        unused
            .flat_map(|(_, returns)| returns.iter().copied())
            .collect()
    };
    // Only other programs call what is not called here.
    let called: HashSet<usize> = calls.iter().map(|(_, f)| *f).collect();
    used.extend((0..chunk.functions.len()).filter(|f| !called.contains(f)));
    // What a function gives on is used if its own result is.
    let mut unused = of_unused(&used);
    loop {
        let before = used.len();
        for (pc, f) in &calls {
            if !used.contains(f) && !top_is_dropped(chunk, &unused, pc + 1) {
                used.insert(*f);
            }
        }
        if used.len() == before {
            return unused;
        }
        unused = of_unused(&used);
    }
}

impl<'a> Plan<'a> {
    fn new(
        chunk: &'a Chunk,
        interner: &'a Interner,
        analysis: &'a Analysis,
        banned: HashSet<u32>,
    ) -> Plan<'a> {
        let mut store_counts: HashMap<u32, usize> = HashMap::new();
        for op in &chunk.ops {
            if let Op::StoreGlobal(s) = op {
                *store_counts.entry(s.index()).or_default() += 1;
            }
        }
        let declared = chunk.declared_fields.iter().enumerate();
        let declared = declared.map(|(at, field)| {
            let key = (interner.resolve(field.owner), interner.resolve(field.name));
            (key, (at, *field))
        });
        Plan {
            declared: declared.collect(),
            chunk,
            interner,
            insts: Vec::new(),
            keys: HashMap::new(),
            globals: BTreeMap::new(),
            store_counts,
            banned,
            boxed_reads: HashSet::new(),
            changed: false,
            structs: Vec::new(),
            struct_keys: HashMap::new(),
            options: BTreeSet::new(),
            empty_reads_zero: false,
            owners: None,
            analysis,
            entries: Vec::new(),
            unused_results: unused_results(chunk),
            needs: Needs::default(),
            clock: Clock::default(),
            general_params: HashMap::new(),
            global_moves: Rc::default(),
        }
    }

    fn found(self, entries: Vec<usize>) -> Found {
        Found {
            insts: self.insts,
            keys: self.keys,
            globals: self.globals,
            structs: self.structs,
            struct_keys: self.struct_keys,
            empty_reads_zero: self.empty_reads_zero,
            entries,
            general_params: self.general_params,
        }
    }

    /// Start with what an earlier plan has found. All code is made again.
    fn go_on_from(&mut self, found: Found) {
        self.insts = found.insts;
        self.keys = found.keys;
        self.globals = found.globals;
        self.structs = found.structs;
        self.struct_keys = found.struct_keys;
        self.empty_reads_zero = found.empty_reads_zero;
        self.entries = found.entries;
        self.general_params = found.general_params;
        for inst in &mut self.insts {
            inst.lowered_at = 0;
            inst.states.clear();
            inst.returns_param = None;
            (inst.impure, inst.writes_mem, inst.counts) = (false, false, false);
        }
    }

    fn inst_changed(&mut self, id: usize) {
        self.changed = true;
        self.clock.now += 1;
        let clocks = &mut self.clock.insts;
        clocks.resize(clocks.len().max(id + 1), 0);
        clocks[id] = self.clock.now;
    }

    fn struct_changed(&mut self, id: u32) {
        self.changed = true;
        self.clock.now += 1;
        let clocks = &mut self.clock.structs;
        clocks.resize(self.structs.len(), 0);
        clocks[id as usize] = self.clock.now;
    }

    fn global_changed(&mut self, global: u32) {
        self.changed = true;
        self.clock.now += 1;
        self.clock.globals.insert(global, self.clock.now);
    }

    /// Has anything changed since `time` that the code of `inst` depends on? `structs` tells when
    /// each struct or a part of it last changed.
    fn is_outdated(&self, inst: &Inst, structs: &[u64]) -> bool {
        let time = inst.lowered_at;
        let needs = &inst.needs;
        let inst_at = |id: &usize| self.clock.insts.get(*id).copied().unwrap_or(0);
        needs.insts.iter().any(|id| inst_at(id) > time)
            || (needs.structs.iter())
                .any(|id| structs.get(*id as usize).is_some_and(|at| *at > time))
            || (needs.globals.iter())
                .any(|g| self.clock.globals.get(g).is_some_and(|at| *at > time))
    }

    /// When each struct or a part of it last changed.
    fn struct_times(&self) -> Vec<u64> {
        let mut times = self.clock.structs.clone();
        times.resize(self.structs.len(), 0);
        loop {
            let mut changed = false;
            for (id, def) in self.structs.iter().enumerate() {
                for field in &def.fields {
                    if let Some(part) = field.ty.struct_id()
                        && times[part as usize] > times[id]
                    {
                        times[id] = times[part as usize];
                        changed = true;
                    }
                }
            }
            if !changed {
                return times;
            }
        }
    }

    /// Struct class for a literal with `label` and `(field, class)` pairs in source order.
    /// Re-registering a known shape joins field classes; a widening marks the plan dirty.
    fn intern_struct(&mut self, label: Option<String>, fields: &[(String, Ty)]) -> Res<u32> {
        let mut sorted: Vec<String> = fields.iter().map(|(n, _)| n.clone()).collect();
        sorted.sort_unstable();
        let key = (label.clone(), sorted);
        if let Some(&id) = self.struct_keys.get(&key) {
            for (name, ty) in fields {
                self.widen_field(id, name, *ty)?;
            }
            return Ok(id);
        }
        let mut out = Vec::with_capacity(fields.len());
        for (name, ty) in fields {
            let ty = *ty;
            if !ty.is_field() && ty != Ty::Unit {
                return Err(format!("struct field `{name}` has class {ty:?}"));
            }
            out.push(SField {
                name: name.clone(),
                member: c_member(name),
                ty,
                num: self.declared_width(label.as_deref(), name),
            });
        }
        let mut members: HashSet<String> = HashSet::new();
        for f in &out {
            // `[]` fields reserve their length member: they widen into arrays later.
            let has_len = f.ty.is_arr() || f.ty == Ty::ArrEmpty;
            if !members.insert(f.member.clone())
                || (has_len && !members.insert(len_member(&f.member)))
            {
                return Err(format!(
                    "struct field `{}` collides with another C member",
                    f.name
                ));
            }
        }
        if let Some(label) = label.as_deref() {
            out.sort_by_key(|field| {
                let known = self.declared.get(&(label, field.name.as_str()));
                known.map_or(usize::MAX, |(at, _)| *at)
            });
        }
        let id = self.structs.len() as u32;
        self.structs.push(Rc::new(SDef {
            label,
            fields: out,
            function: None,
        }));
        self.struct_keys.insert(key, id);
        self.struct_changed(id);
        Ok(id)
    }

    fn declared_width(&self, label: Option<&str>, field: &str) -> Option<Num> {
        match self.declared.get(&(label?, field)) {
            Some((_, field)) => match field.held {
                Some(Held::Num(num)) => Some(num),
                _ => None,
            },
            None => None,
        }
    }

    /// Join `ty` into field `name` of struct `id`.
    fn widen_field(&mut self, id: u32, name: &str, ty: Ty) -> Res<bool> {
        let def = &self.structs[id as usize];
        let Some(at) = def.fields.iter().position(|f| f.name == name) else {
            return Err(format!("struct has no field `{name}`"));
        };
        let f = &def.fields[at];
        let j = f.ty.join_field(ty);
        if !j.is_field() && j != Ty::Unit {
            return Err(format!(
                "struct field `{name}` holds conflicting classes ({:?} vs {ty:?})",
                f.ty
            ));
        }
        if j == f.ty {
            return Ok(false);
        }
        Rc::make_mut(&mut self.structs[id as usize]).fields[at].ty = j;
        while self.contains_itself(id, id) {
            // A value of its own type that may be missing is a general value.
            if !self.cut_cycle(id, id) {
                return Err(format!("struct field `{name}` holds the struct itself"));
            }
        }
        self.struct_changed(id);
        Ok(true)
    }

    /// Makes an optional field general through which struct `at` has struct `id` inside.
    fn cut_cycle(&mut self, id: u32, at: u32) -> bool {
        for i in 0..self.structs[at as usize].fields.len() {
            let ty = self.structs[at as usize].fields[i].ty;
            let Some(inner) = ty.inner_struct() else {
                continue;
            };
            if inner != id && !self.contains_itself(id, inner) {
                continue;
            }
            if matches!(ty, Ty::Opt(_)) {
                Rc::make_mut(&mut self.structs[at as usize]).fields[i].ty = Ty::Dyn;
                self.struct_changed(at);
                return true;
            }
            if inner != id && self.cut_cycle(id, inner) {
                return true;
            }
        }
        false
    }

    /// The optional values that the program has.
    fn all_options(&self) -> BTreeSet<Part> {
        let fields = self.structs.iter().flat_map(|def| &def.fields);
        let fields = fields.map(|field| field.ty);
        let params = self.insts.iter().flat_map(|inst| &inst.params).copied();
        let parts = fields.chain(params).filter_map(|ty| match ty {
            Ty::Opt(part) => Some(part),
            _ => None,
        });
        parts.chain(self.options.iter().copied()).collect()
    }

    /// Does struct `at` have struct `id` inside, not counting what sits behind an array?
    fn contains_itself(&self, id: u32, at: u32) -> bool {
        let inner = |f: &SField| f.ty.inner_struct();
        let mut inside = self.structs[at as usize].fields.iter().filter_map(inner);
        inside.any(|inner| inner == id || self.contains_itself(id, inner))
    }

    /// Does a value of class `ty` (transitively) own array storage?
    fn holds_arr(&self, ty: Ty) -> bool {
        match ty {
            t if t.is_arr() => true,
            Ty::Opt(part) => self.holds_arr(part.ty()),
            Ty::Struct(id) => self.structs[id as usize]
                .fields
                .iter()
                .any(|f| self.holds_arr(f.ty)),
            _ => false,
        }
    }

    /// Whether the caller gives argument `i` of class `ty` to the function `fi`, which changes or
    /// keeps it: if the caller has no more use for it, nothing is copied. Lists of one class are
    /// only lent.
    fn takes_over(&self, fi: usize, i: usize, ty: Ty) -> bool {
        matches!(ty, Ty::Str | Ty::Dyn | Ty::Struct(_))
            && self.holds_ptr(ty)
            && self.analysis.takes(fi, i as u16)
    }

    /// Does a value of class `ty` (transitively) carry a heap pointer (string or array)?
    fn holds_ptr(&self, ty: Ty) -> bool {
        self.holds_ptr_in(ty, &mut Vec::new())
    }

    fn holds_ptr_in(&self, ty: Ty, seen: &mut Vec<u32>) -> bool {
        match ty {
            Ty::Str | Ty::Dyn | Ty::Top => true,
            t if t.is_arr() => true,
            Ty::Opt(part) => self.holds_ptr_in(part.ty(), seen),
            Ty::Struct(id) => {
                if seen.contains(&id) {
                    return false;
                }
                seen.push(id);
                self.structs[id as usize]
                    .fields
                    .iter()
                    .any(|f| self.holds_ptr_in(f.ty, seen))
            }
            _ => false,
        }
    }

    /// Approximate C byte size of a value of class `ty` (stack-buffer budget only).
    fn size_of(&self, ty: Ty) -> usize {
        match ty {
            Ty::Struct(id) => self.structs[id as usize]
                .fields
                .iter()
                .map(|f| self.size_of(f.ty))
                .sum::<usize>()
                .max(8),
            t if t.is_arr() => 16,
            Ty::Opt(part) => 8 + self.size_of(part.ty()),
            _ => 8,
        }
    }

    /// Element bytes of array class `arr` (stack-buffer budget only).
    fn elem_bytes(&self, arr: Ty) -> usize {
        if let Some(num) = arr.narrow() {
            return match num {
                Num::I8 | Num::U8 => 1,
                Num::I16 | Num::U16 => 2,
                Num::I32 | Num::U32 | Num::F32 => 4,
            };
        }
        arr.elem().map_or(8, |e| self.size_of(e))
    }

    /// How many function values are inside each other in one of class `ty`, at most.
    fn function_depth(&self, ty: Ty) -> usize {
        let Some(id) = ty.inner_struct() else {
            return 0;
        };
        let def = &self.structs[id as usize];
        let inner = def.fields.iter().map(|f| self.function_depth(f.ty));
        inner.max().unwrap_or(0) + usize::from(def.function.is_some())
    }

    /// The functions of the function values in one of class `ty`.
    fn functions_in(&self, ty: Ty, seen: &mut Vec<u32>, out: &mut BTreeSet<usize>) {
        let Some(id) = ty.struct_id() else {
            return;
        };
        if seen.contains(&id) {
            return;
        }
        seen.push(id);
        let def = &self.structs[id as usize];
        out.extend(def.function);
        for f in &def.fields {
            self.functions_in(f.ty, seen, out);
        }
    }

    /// Can `sup_box_s{id}` build a boxed object for this struct?
    fn boxable(&self, id: u32) -> bool {
        self.boxable_in(id, &mut Vec::new())
    }

    fn boxable_in(&self, id: u32, path: &mut Vec<u32>) -> bool {
        // A struct reachable from itself through array fields has no finite helper order.
        if path.contains(&id) {
            return false;
        }
        path.push(id);
        let ok = self.structs[id as usize].fields.iter().all(|f| match f.ty {
            Ty::Unit => true,
            t => match t.struct_id() {
                Some(inner) => self.boxable_in(inner, path),
                None => t.is_field(),
            },
        });
        path.pop();
        ok
    }

    /// Can the copy helpers of this struct be defined in order? Only direct recursion can.
    fn copyable(&self, id: u32, path: &mut Vec<u32>) -> bool {
        if path.contains(&id) {
            return path.last() == Some(&id);
        }
        path.push(id);
        let fields = &self.structs[id as usize].fields;
        let mut inner = fields.iter().filter_map(|f| f.ty.struct_id());
        let ok = inner.all(|id| self.copyable(id, path));
        path.pop();
        ok
    }

    fn inst_name(&self, fi: Option<usize>) -> String {
        match fi {
            None => "module".into(),
            Some(fi) => {
                let f = &self.chunk.functions[fi];
                let owner = f
                    .owner
                    .map(|o| format!("{}_", sanitize(self.interner.resolve(o))))
                    .unwrap_or_default();
                format!("{owner}{}", sanitize(self.interner.resolve(f.name)))
            }
        }
    }

    fn add_inst(&mut self, fi: Option<usize>, params: Vec<Ty>) -> usize {
        let id = self.insts.len();
        self.options.extend(params.iter().filter_map(|ty| match ty {
            Ty::Opt(part) => Some(*part),
            _ => None,
        }));
        let name = self.inst_name(fi);
        self.keys.insert((fi, params.clone()), id);
        self.insts.push(Inst {
            fi,
            params,
            replaced: BTreeSet::new(),
            ret: Ty::Bot,
            failed: None,
            body: String::new(),
            decls: String::new(),
            prologue: String::new(),
            callees: BTreeSet::new(),
            dyn_calls: BTreeSet::new(),
            saw_bot: false,
            impure: false,
            writes_mem: false,
            returns_param: None,
            counts: false,
            parallel: false,
            leaf_pure: false,
            has_loops: false,
            nops: 0,
            name,
            param_vars: HashSet::new(),
            sig_params: String::new(),
            exit_super_val: false,
            fails: false,
            nones: false,
            pushed: BTreeMap::new(),
            lists_in_place: BTreeSet::new(),
            needs: Needs::default(),
            lowered_at: 0,
            states: HashMap::new(),
            general_lists: false,
        });
        self.inst_changed(id);
        id
    }

    /// Request (creating on demand) the instance of `fi` for concrete argument classes.
    /// `None` when the signature cannot be unboxed (caller must use the boxed entry).
    fn request(&mut self, fi: usize, args: &[Ty]) -> Option<usize> {
        let f = &self.chunk.functions[fi];
        // Typed code does not run `drop` methods.
        let kinds = &self.chunk.drops.kinds;
        if f.arity as usize != args.len()
            || f.drops
            || kinds
                .iter()
                .any(|k| k.function.map(usize::from) == Some(fi))
        {
            return None;
        }
        let mut params = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let declared = f.param_tags.get(i).copied().and_then(Ty::from_tag);
            let t = match (declared, *a) {
                (_, Ty::Top | Ty::Bot | Ty::Range | Ty::ArrEmpty) => return None,
                (None, a) => a,
                (Some(d), a) if d == a => a,
                (Some(Ty::F64), Ty::I64) => Ty::F64,
                (Some(Ty::I64), Ty::Bool) => Ty::I64,
                // The parameter is declared `[u8]`, so that is what it is from here on.
                (Some(BYTES), Ty::Bytes(_)) => BYTES,
                // As in general code, its items are looked at when they are used.
                (Some(d), Ty::Dyn) if d.is_arr() => Ty::Dyn,
                _ => return None,
            };
            params.push(t);
        }
        let mut key = (Some(fi), params);
        while let Some(general) = self.general_params.get(&key) {
            key.1.clone_from(general);
        }
        let id = match self.keys.get(&key) {
            Some(&id) => id,
            None => self.add_inst(key.0, key.1),
        };
        if self.insts[id].failed.is_some() {
            None
        } else {
            Some(id)
        }
    }

    fn global_name(&self, idx: u32, sym: super_core::SymId) -> String {
        format!("g_{}_{idx}", sanitize(self.interner.resolve(sym)))
    }
}

pub(super) fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        if c == '_' && crate::c_keywords::reads_as_escape(s, i) {
            out.push_str("__5f");
        } else if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if c == super_core::names::SCOPE_MARK {
            out.push_str("__m");
        } else {
            // `Box[i64]` and `Box_i64_` are two types.
            let _ = write!(out, "__{:x}", c as u32);
        }
    }
    if out.is_empty() { "anon".into() } else { out }
}

// ---------------------------------------------------------------------------------------
// Lowering of one instance
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum BinK {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinK {
    fn is_cmp(self) -> bool {
        matches!(
            self,
            BinK::Eq | BinK::Ne | BinK::Lt | BinK::Le | BinK::Gt | BinK::Ge
        )
    }
    fn c_op(self) -> &'static str {
        match self {
            BinK::Add => "+",
            BinK::Sub => "-",
            BinK::Mul => "*",
            BinK::Div => "/",
            BinK::Rem => "%",
            BinK::Eq => "==",
            BinK::Ne => "!=",
            BinK::Lt => "<",
            BinK::Le => "<=",
            BinK::Gt => ">",
            BinK::Ge => ">=",
        }
    }
}

fn fold(k: BinK, a: Cst, b: Cst) -> Option<Cst> {
    let float = matches!(a, Cst::F(_)) || matches!(b, Cst::F(_));
    if float {
        let (x, y) = (a.as_f(), b.as_f());
        return Some(match k {
            BinK::Add => Cst::F(x + y),
            BinK::Sub => Cst::F(x - y),
            BinK::Mul => Cst::F(x * y),
            BinK::Div => Cst::F(x / y),
            BinK::Rem => Cst::F(x % y),
            BinK::Eq => Cst::B(x == y),
            BinK::Ne => Cst::B(x != y),
            BinK::Lt => Cst::B(x < y),
            BinK::Le => Cst::B(x <= y),
            BinK::Gt => Cst::B(x > y),
            BinK::Ge => Cst::B(x >= y),
        });
    }
    if let (Cst::B(x), Cst::B(y)) = (a, b) {
        match k {
            BinK::Eq => return Some(Cst::B(x == y)),
            BinK::Ne => return Some(Cst::B(x != y)),
            _ => {}
        }
    }
    let (x, y) = (a.as_i(), b.as_i());
    Some(match k {
        BinK::Add => Cst::I(x.wrapping_add(y)),
        BinK::Sub => Cst::I(x.wrapping_sub(y)),
        BinK::Mul => Cst::I(x.wrapping_mul(y)),
        // A zero divisor stops the program when the op runs.
        BinK::Div | BinK::Rem if y == 0 => return None,
        BinK::Div => Cst::I(x.wrapping_div(y)),
        BinK::Rem => Cst::I(x.wrapping_rem(y)),
        BinK::Eq => Cst::B(x == y),
        BinK::Ne => Cst::B(x != y),
        BinK::Lt => Cst::B(x < y),
        BinK::Le => Cst::B(x <= y),
        BinK::Gt => Cst::B(x > y),
        BinK::Ge => Cst::B(x >= y),
    })
}

/// How several threads can share the rounds of a loop.
#[derive(Clone, Debug)]
struct Shared {
    /// Variables that the rounds only add to.
    sums: Vec<String>,
    /// The body holds or releases memory.
    counts: bool,
    /// Locals of the body that own memory.
    own: Vec<(String, Ty)>,
}

struct LoopFrame {
    head: usize,
    close: usize,
    done: usize,
    explicit_par: bool,
    head_state: State,
    kind: IterKind,
    written: BTreeSet<String>,
    slot_writes: HashMap<u16, u32>,
    slot_reads: HashMap<u16, u32>,
    slot_rmw: HashMap<u16, u32>,
    stores: Vec<(u32, Option<Lin>)>,
    loads: Vec<(u32, Option<Lin>)>,
    impure: bool,
    counts: bool,
    early_exit: bool,
    parent: Option<usize>,
}

#[derive(Default)]
struct Lowered {
    body: String,
    decls: String,
    prologue: String,
    ret: Ty,
    callees: BTreeSet<usize>,
    dyn_calls: BTreeSet<usize>,
    saw_bot: bool,
    impure: bool,
    writes_mem: bool,
    /// Holds or releases memory, itself or through a callee.
    returns_param: Option<usize>,
    counts: bool,
    /// Threads run code that holds and releases memory.
    parallel: bool,
    leaf_pure: bool,
    has_loops: bool,
    nops: usize,
    param_vars: HashSet<String>,
    sig_params: String,
    exit_super_val: bool,
    fails: bool,
    nones: bool,
    pushed: BTreeMap<usize, Ty>,
    lists_in_place: BTreeSet<(usize, u16)>,
}

struct Lw<'p, 'a> {
    plan: &'p mut Plan<'a>,
    chunk: &'a Chunk,
    interner: &'a Interner,
    inst: usize,
    fi: Option<usize>,
    start: usize,
    end: usize,
    nslots: usize,
    targets: HashSet<usize>,
    loop_pcs: Vec<bool>,
    target_state: HashMap<usize, State>,
    next_target: HashMap<usize, State>,
    out: String,
    vars: BTreeMap<String, (String, String)>,
    bufs: BTreeMap<String, (String, usize)>,
    st: State,
    vs: Vec<V>,
    live: bool,
    loops: Vec<LoopFrame>,
    shares: HashMap<usize, (Option<Shared>, Option<usize>)>,
    serial_notes: HashMap<usize, String>,
    par_next: bool,
    iter_root: HashMap<usize, u32>,
    /// The variable whose list a loop goes through.
    iter_slot: HashMap<usize, u16>,
    ret_cur: Ty,
    is_module: bool,
    param_vars: HashSet<String>,
    mut_value_params: Vec<(usize, Ty)>,
    saw_bot: bool,
    callees: BTreeSet<usize>,
    dyn_calls: BTreeSet<usize>,
    impure: bool,
    writes_mem: bool,
    /// Holds or releases memory, itself or through a callee.
    counts: bool,
    has_calls: bool,
    has_loops: bool,
    tmp_id: usize,
    mut_param: Vec<bool>,
    /// Locals with an `x = x + …` run ([`append_run`]): text that grows in place, with its
    /// length in `l{s}_sn` (-1 when it is not known).
    append_slots: HashSet<u16>,
    /// Variables that are changed in place somewhere.
    changed_slots: HashSet<u16>,
    /// Ownership facts about this body.
    marks: Option<&'a Marks>,
    /// Does the current op store into a list of unknown numbers? See [`Chunk::open_stores`].
    open_store: bool,
    /// The op that is being lowered.
    pc: usize,
    /// Class of every variable that can own memory.
    owners: HashMap<String, Ty>,
    /// Variables whose hold belongs to a value on the abstract stack.
    owned: Vec<(String, Ty)>,
    /// Operands of the op at hand.
    popped: Vec<V>,
    /// Variables that borrow: the owned variables and the slots that they depend on.
    lent: HashMap<String, (Vec<String>, Vec<u16>)>,
    /// By-value parameters that the body writes.
    param_own: BTreeSet<u16>,
    param_own_changed: bool,
    /// A value on its way through a temporary that the op at this index reads.
    passing: Option<(usize, V)>,
    /// Array identities of the results so far.
    ret_roots: BTreeSet<u32>,
    parallel: bool,
    /// Class of the value on top of the stack after each op.
    pushed: BTreeMap<usize, Ty>,
    /// See [`Inst::lists_in_place`].
    lists_in_place: BTreeSet<(usize, u16)>,
    /// Last boxed call's `SuperVal` in module code — becomes the process exit value.
    module_exit: Option<String>,
    fails: bool,
    nones: bool,
}

impl<'p, 'a> Lw<'p, 'a> {
    fn new(plan: &'p mut Plan<'a>, inst: usize) -> Lw<'p, 'a> {
        let chunk = plan.chunk;
        let interner = plan.interner;
        let fi = plan.insts[inst].fi;
        let (start, end) = match fi {
            Some(fi) => fn_range(chunk, fi),
            None => module_range(chunk),
        };
        let mut nslots = fi
            .map(|fi| chunk.functions[fi].local_count as usize)
            .unwrap_or(0)
            .max(plan.insts[inst].params.len());
        let mut targets = HashSet::new();
        let mut loop_pcs = vec![false; end.saturating_sub(start) + 1];
        for pc in start..end {
            let t = match &chunk.ops[pc] {
                Op::Jump(t)
                | Op::JumpIfFalse(t)
                | Op::JumpIfTrue(t)
                | Op::JumpIfLt(t)
                | Op::JumpIfGe(t)
                | Op::JumpIfEq(t)
                | Op::JumpIfNe(t)
                | Op::IterNext(t) => Some(*t as usize),
                Op::LoopStep { body, .. } => Some(*body as usize),
                _ => None,
            };
            if let Some(t) = t {
                targets.insert(t);
                if t <= pc && t >= start {
                    for p in t..=pc {
                        loop_pcs[p - start] = true;
                    }
                }
            }
            match &chunk.ops[pc] {
                Op::LoadLocal(s) | Op::StoreLocal(s) => nslots = nslots.max(*s as usize + 1),
                Op::Move(a, b) => nslots = nslots.max(*a.max(b) as usize + 1),
                Op::CallMut(_, _, wb) => {
                    if let Some(list) = chunk.mut_writebacks.get(*wb as usize) {
                        for (s, _) in list {
                            nslots = nslots.max(*s as usize + 1);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut mut_param: Vec<bool> = fi
            .map(|fi| chunk.functions[fi].mut_params.clone())
            .unwrap_or_default();
        for p in &plan.insts[inst].replaced {
            // Like any variable, until its value goes back.
            mut_param[*p] = false;
        }
        let append_slots = (start..end)
            .filter_map(|pc| match chunk.ops[pc] {
                Op::LoadLocal(s) if !mut_param.get(s as usize).copied().unwrap_or(false) => {
                    append_run(chunk, &targets, pc, end).map(|_| s)
                }
                _ => None,
            })
            .collect();
        Lw {
            chunk,
            interner,
            inst,
            fi,
            start,
            end,
            nslots,
            targets,
            loop_pcs,
            target_state: HashMap::new(),
            next_target: HashMap::new(),
            out: String::new(),
            vars: BTreeMap::new(),
            bufs: BTreeMap::new(),
            st: State::new(nslots),
            vs: Vec::new(),
            live: true,
            loops: Vec::new(),
            shares: HashMap::new(),
            serial_notes: HashMap::new(),
            owners: HashMap::new(),
            owned: Vec::new(),
            popped: Vec::new(),
            lent: HashMap::new(),
            param_own: BTreeSet::new(),
            param_own_changed: false,
            passing: None,
            ret_roots: BTreeSet::new(),
            parallel: false,
            par_next: false,
            iter_root: HashMap::new(),
            iter_slot: HashMap::new(),
            ret_cur: plan.insts[inst].ret,
            is_module: fi.is_none(),
            param_vars: HashSet::new(),
            mut_value_params: Vec::new(),
            saw_bot: false,
            callees: BTreeSet::new(),
            dyn_calls: BTreeSet::new(),
            impure: false,
            writes_mem: false,
            counts: false,
            has_calls: false,
            has_loops: false,
            tmp_id: 0,
            mut_param,
            append_slots,
            changed_slots: changed_slots(chunk, start..end),
            open_store: false,
            pc: 0,
            marks: plan.owners.and_then(|a| match fi {
                Some(fi) => a.marks.get(&fi),
                None => Some(&a.top),
            }),
            pushed: BTreeMap::new(),
            lists_in_place: BTreeSet::new(),
            plan,
            module_exit: None,
            fails: false,
            nones: false,
        }
    }

    // ----- small utilities --------------------------------------------------------------

    fn err<T>(&self, msg: impl Into<String>) -> Res<T> {
        Err(msg.into())
    }

    fn declare(&mut self, name: &str, cty: &str, init: &str) {
        self.vars
            .entry(name.to_string())
            .or_insert_with(|| (cty.to_string(), init.to_string()));
    }

    fn declare_pair(&mut self, base: &str, ty: Ty) -> (String, String) {
        let (a, b) = names(base, ty);
        match ty {
            Ty::Range => {
                self.declare(&a, "int64_t ", "0");
                self.declare(&b, "int64_t ", "0");
            }
            t if t.is_arr() => {
                self.declare(&a, &t.cty(), "nullptr");
                self.declare(&b, "int64_t ", "0");
            }
            t if t.is_scalar() || t == Ty::Str || t.is_struct() || t == Ty::Dyn => {
                self.declare(&a, &t.cty(), t.zero())
            }
            Ty::Opt(part) => {
                self.plan.options.insert(part);
                self.declare(&a, &ty.cty(), ty.zero());
            }
            _ => {}
        }
        if self.owns(ty) {
            self.owners.insert(a.clone(), ty);
        }
        (a, b)
    }

    /// Declare the pointer / length / capacity variables of a growable array local.
    fn declare_arr_vars(&mut self, base: &str, ty: Ty) -> (String, String, String) {
        let (p, n) = self.declare_pair(base, ty);
        let c = cap_name(&p);
        self.declare(&c, "int64_t ", "0");
        (p, n, c)
    }

    fn fresh(&mut self, prefix: &str) -> String {
        self.tmp_id += 1;
        format!("{prefix}{}", self.tmp_id)
    }

    fn line(&mut self, s: &str) {
        self.out.push_str("    ");
        for _ in 0..self.loops.len() {
            self.out.push_str("  ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// `lhs = rhs;` that records the write for every enclosing loop region.
    fn assign(&mut self, lhs: &str, rhs: &str) {
        if lhs == rhs {
            return;
        }
        self.note_write_var(lhs);
        self.line(&format!("{lhs} = {rhs};"));
    }

    fn nparams(&self) -> u32 {
        self.plan.insts[self.inst].params.len() as u32
    }

    /// Whether variables of this class hold memory.
    fn owns(&self, ty: Ty) -> bool {
        ty.has_repr() && self.plan.holds_ptr(ty)
    }

    /// Memory is held or released here: such code runs in parallel only when the source says so.
    fn note_count(&mut self) {
        self.counts = true;
        for f in &mut self.loops {
            f.counts = true;
        }
    }

    /// Expression for `a` with one more holder.
    fn hold_expr(&self, ty: Ty, a: &str) -> String {
        match ty {
            Ty::Str => format!("sup_hold_text({a})"),
            Ty::Struct(id) => format!("sup_hold_s{id}({a})"),
            Ty::Opt(part) => format!("sup_hold_{}({a})", part.name()),
            Ty::Dyn => format!("super_clone({a})"),
            t => format!("({})sup_hold({a})", t.cty().trim_end()),
        }
    }

    /// Statement that gives up the hold of `a` (an array of `n` elements).
    fn drop_code(&self, ty: Ty, a: &str, n: &str) -> String {
        drop_code(self.plan, ty, a, n)
    }

    /// Does the text of `v` read the variable `name`, directly or through what it lends?
    fn touches(&self, text: &str, name: &str) -> bool {
        idents(text).any(|id| {
            id == name
                || self
                    .lent
                    .get(id)
                    .is_some_and(|(owners, _)| owners.iter().any(|o| o == name))
        })
    }

    fn refers(&self, v: &V, name: &str) -> bool {
        [&v.a, &v.b, &v.c, &v.ferr]
            .into_iter()
            .chain(v.chr_code.as_ref())
            .any(|text| self.touches(text, name))
    }

    /// Does `v` read local slot `slot`, or with [`ELEM_DEP`] something that lives in an array?
    fn reads_slot(&self, v: &V, slot: u16) -> bool {
        if v.deps.contains(&slot) {
            return true;
        }
        let local = format!("l{slot}_");
        [&v.a, &v.b, &v.c].into_iter().any(|text| {
            idents(text).any(|id| {
                slot != ELEM_DEP && id.starts_with(&local)
                    || self
                        .lent
                        .get(id)
                        .is_some_and(|(_, deps)| deps.contains(&slot))
            })
        })
    }

    /// The variables in `owned` that the expressions of `from` read.
    fn owners_of(&self, from: &[&V]) -> Vec<String> {
        let names = self.owned.iter().map(|(name, _)| name);
        names
            .filter(|name| from.iter().any(|v| self.refers(v, name)))
            .cloned()
            .collect()
    }

    /// Text that is part of the program, or an array in this frame: nothing to count.
    fn is_static(&self, v: &V) -> bool {
        v.a.starts_with("SUPER_STR_")
            || v.a.starts_with("SUP_LIT(")
            || v.a == "nullptr"
            || self.bufs.contains_key(&v.a)
    }

    /// The variable `name` has the only hold on a new value.
    fn give(&mut self, name: &str, ty: Ty) {
        self.note_count();
        if !self.owned.iter().any(|(n, _)| n == name) {
            self.owned.push((name.to_string(), ty));
        }
    }

    /// The hold of `v` goes to the caller, if `v` has one that nothing else on the stack needs.
    fn take_owned(&mut self, v: &V) -> Option<String> {
        let at = self.owned.iter().position(|(name, _)| *name == v.a)?;
        let readers = self.vs.iter().chain(&self.popped);
        if readers.filter(|r| self.refers(r, &v.a)).count() > 1 {
            return None;
        }
        self.owned.remove(at);
        if !v.a.starts_with('l') {
            return Some(v.a.clone());
        }
        let base = self.fresh("t");
        let (tmp, _) = names(&base, v.ty);
        self.declare(&tmp, &v.ty.cty(), v.ty.zero());
        self.assign(&tmp, &v.a);
        self.empty_local(&v.a.clone(), v.ty);
        Some(tmp)
    }

    /// An owned expression for `v`, to be evaluated exactly once: its own hold when it has one,
    /// else a new one.
    fn take(&mut self, v: &V) -> String {
        if !self.owns(v.ty) || self.is_static(v) || v.chr_code.is_some() {
            return v.a.clone();
        }
        if let Some(own) = self.take_owned(v) {
            return own;
        }
        self.note_count();
        self.hold_expr(v.ty, &v.a)
    }

    /// The local variable `name` holds nothing from here on.
    fn empty_local(&mut self, name: &str, ty: Ty) {
        self.assign(name, &ty.zero_expr());
        self.st.held.remove(name);
    }

    /// Statement `lhs = new`, taking `new` over. `n` is the place and new value of an array's
    /// length. The value that was there is released when `filled`.
    fn put_code(
        &self,
        lhs: &str,
        ty: Ty,
        new: &str,
        n: Option<(&str, &str)>,
        filled: bool,
    ) -> String {
        let len = match n {
            Some((place, len)) if place != len => format!(" {place} = {len};"),
            _ => String::new(),
        };
        if !filled || !self.owns(ty) {
            return format!("{lhs} = {new};{len}");
        }
        let cty = ty.cty();
        let old_n = match n {
            Some((place, _)) if self.parts(ty) != "NULL" => {
                format!(" int64_t old_n = {place};")
            }
            _ => String::new(),
        };
        let release = self.drop_code(ty, "old", "old_n");
        format!("{{ {cty}old = {lhs};{old_n} {lhs} = {new};{len} {release} }}")
    }

    /// Store an owned value in the variable `name` of a local.
    fn put_local(&mut self, name: &str, ty: Ty, new: &str, len: Option<&str>) {
        let filled = self.st.held.contains_key(name);
        let place = format!("{name}_n");
        self.owned.retain(|(n, _)| n != name);
        self.note_write_var(name);
        if len.is_some() {
            self.note_write_var(&place);
        }
        if filled {
            self.note_count();
        }
        let code = self.put_code(name, ty, new, len.map(|n| (place.as_str(), n)), filled);
        self.line(&code);
        self.rewritten(name);
        if self.owns(ty) {
            self.st.held.insert(name, ty);
        }
    }

    /// A text variable that grows in place got another text: its length is not known.
    fn rewritten(&mut self, name: &str) {
        if let Some(reset) = self.reset_len(name) {
            self.line(&reset);
        }
    }

    fn reset_len(&mut self, name: &str) -> Option<String> {
        let slot: u16 = name.strip_prefix('l')?.strip_suffix("_s")?.parse().ok()?;
        self.append_slots.contains(&slot).then(|| {
            let n = format!("{name}n");
            self.declare(&n, "int64_t ", "-1");
            self.note_write_var(&n);
            format!("{n} = -1;")
        })
    }

    /// Function that walks the elements of array class `arr`, for elements that hold memory.
    fn parts(&self, arr: Ty) -> String {
        parts_fn(self.plan, arr)
    }

    /// Release the variables in `owned` that nothing on the stack reads.
    fn flush(&mut self) {
        self.popped.clear();
        let mut at = 0;
        while at < self.owned.len() {
            let (name, ty) = self.owned[at].clone();
            if self.vs.iter().any(|v| self.refers(v, &name)) {
                at += 1;
                continue;
            }
            self.owned.remove(at);
            let code = self.drop_code(ty, &name, &format!("{name}_n"));
            self.line(&code);
            if name.starts_with('l') {
                self.empty_local(&name, ty);
            }
        }
    }

    /// Variables in `owned` that the stack does not carry over a jump, with the code that
    /// releases them. Everything else on the stack sits in its canonical variable.
    fn leftovers(&self) -> (String, Vec<String>) {
        let mut code = String::new();
        let mut names = Vec::new();
        for (name, ty) in &self.owned {
            if self.vs.iter().any(|v| v.a == *name) {
                continue;
            }
            code.push_str(&self.drop_code(*ty, name, &format!("{name}_n")));
            code.push(' ');
            if name.starts_with('l') {
                let _ = write!(code, "{name} = {}; ", ty.zero_expr());
                names.push(name.clone());
            }
        }
        (code, names)
    }

    /// Release everything that this frame holds, before it returns.
    fn leave_code(&self) -> String {
        let mut code = String::new();
        let mut all: Holders = self.st.held.clone();
        for (name, ty) in &self.owned {
            all.insert(name.as_str(), *ty);
        }
        for (i, ty) in &self.mut_value_params {
            all.remove(&names(&format!("l{i}"), *ty).0);
        }
        for it in &self.st.iters {
            if let IterKind::Arr(ty) = it.kind
                && ty != Ty::ArrEmpty
            {
                all.insert(format!("it{}_a", it.head), ty);
            }
            if it.kind == IterKind::Dyn {
                let _ = write!(code, "sup_iter_end(&it{}_d); ", it.head);
            }
        }
        for (name, ty) in all.iter() {
            let n = match name.strip_suffix("_a") {
                Some(it) if name.starts_with("it") => format!("{it}_n"),
                _ => format!("{name}_n"),
            };
            code.push_str(&self.drop_code(ty, name, &n));
            code.push(' ');
        }
        code
    }

    /// Whatever refers to the variable `name` gets storage of its own.
    fn settle_refs(&mut self, pc: usize, name: &str) -> Res<()> {
        for i in 0..self.vs.len() {
            if self.refers(&self.vs[i], name) {
                self.mat(i);
            }
        }
        for j in 0..self.st.lelem.len() {
            let Some(elem) = self.st.lelem[j].clone() else {
                continue;
            };
            if !self.touches(&elem.a, name) {
                continue;
            }
            self.st.lelem[j] = None;
            if slot_live_after(self.chunk, pc, j as u16, self.end, self.nslots) {
                let ty = self.st.locals[j];
                self.note_param_write(j as u16);
                let (var, _) = self.declare_pair(&format!("l{j}"), ty);
                let mut v = V::new(ty, elem.a);
                v.deps = elem.deps;
                let new = self.take(&v);
                self.put_local(&var, ty, &new, None);
            }
        }
        Ok(())
    }

    // ----- region event recording -------------------------------------------------------

    fn note_write_var(&mut self, name: &str) {
        for f in &mut self.loops {
            f.written.insert(name.to_string());
        }
    }
    fn note_slot_write(&mut self, s: u16, rmw: bool) {
        self.not_told(s);
        for f in &mut self.loops {
            *f.slot_writes.entry(s).or_default() += 1;
            if rmw {
                *f.slot_rmw.entry(s).or_default() += 1;
            }
        }
    }
    fn note_slot_read(&mut self, s: u16) {
        for f in &mut self.loops {
            *f.slot_reads.entry(s).or_default() += 1;
        }
    }
    fn note_store(&mut self, root: u32, lin: Option<Lin>) {
        // Callers do not see what happens to an array that was made here.
        self.writes_mem |= !(ALLOC_ROOT..GLOBAL_ROOT).contains(&root);
        for f in &mut self.loops {
            f.stores.push((root, lin.clone()));
        }
    }
    /// Is local slot `s` an `@` list whose variable the caller has passed?
    fn is_replaced(&self, s: usize) -> bool {
        self.plan.insts[self.inst].replaced.contains(&s)
    }

    /// The `@` list in slot `s` gets another length or other storage. Typed code for the function
    /// starts again with the caller's variable for it.
    fn replace_list<T>(&mut self, s: usize) -> Res<T> {
        self.plan.insts[self.inst].replaced.insert(s);
        self.plan.inst_changed(self.inst);
        self.err("an `@` list is replaced")
    }

    /// Is local slot `s` one of this frame's `@` parameters?
    fn is_mut_param_slot(&self, s: usize) -> bool {
        self.fi.is_some()
            && s < self.plan.insts[self.inst].params.len()
            && self.mut_param.get(s).copied().unwrap_or(false)
    }
    fn note_load(&mut self, root: u32, lin: Option<Lin>) {
        for f in &mut self.loops {
            f.loads.push((root, lin.clone()));
        }
    }
    fn note_impure(&mut self) {
        self.impure = true;
        for f in &mut self.loops {
            f.impure = true;
        }
    }

    // ----- stack helpers ----------------------------------------------------------------

    fn push(&mut self, v: V) {
        let part = match v.ty {
            Ty::Opt(part) => part.ty(),
            ty => ty,
        };
        if let Some(id) = part.struct_id() {
            self.plan.needs.structs.insert(id);
        }
        self.vs.push(v);
    }

    fn pop(&mut self) -> Res<V> {
        let v = self.pop_or_none()?;
        self.whole(v)
    }

    /// [`Self::pop`] that leaves an optional value as it is.
    fn pop_or_none(&mut self) -> Res<V> {
        let v = self.pop_lazy()?;
        Ok(self.force(v))
    }

    /// An optional value becomes a general one, which everything takes.
    fn whole(&mut self, v: V) -> Res<V> {
        match v.ty {
            Ty::Opt(_) => {
                let made = self.general(&v)?;
                self.popped.push(made.clone());
                Ok(made)
            }
            _ => Ok(v),
        }
    }

    /// [`Self::pop`] that leaves `chr(c)` unevaluated.
    fn pop_lazy(&mut self) -> Res<V> {
        let v = self
            .vs
            .pop()
            .ok_or_else(|| "abstract stack underflow".to_string())?;
        self.popped.push(v.clone());
        Ok(v)
    }

    fn pop_args(&mut self, n: usize) -> Res<Vec<V>> {
        let args = self.pop_args_or_none(n)?;
        args.into_iter().map(|v| self.whole(v)).collect()
    }

    /// [`Self::pop_args`] that leaves optional values as they are.
    fn pop_args_or_none(&mut self, n: usize) -> Res<Vec<V>> {
        if self.vs.len() < n {
            return self.err("abstract stack underflow");
        }
        let args = self.vs.split_off(self.vs.len() - n);
        self.popped.extend(args.iter().cloned());
        Ok(args.into_iter().map(|v| self.force(v)).collect())
    }

    /// Evaluate a pending `chr(c)`.
    fn force(&mut self, v: V) -> V {
        if v.chr_code.is_none() {
            return v;
        }
        let made = self.eager(Ty::Str, &v.a);
        self.popped.push(made.clone());
        made
    }

    fn canon(&self, depth: usize, ty: Ty) -> (String, String) {
        names(&format!("s{depth}"), ty)
    }

    /// Spill stack entry `i` into its canonical C variable(s).
    fn mat(&mut self, i: usize) {
        let v = self.vs[i].clone();
        if !(v.ty.has_repr() || v.ty == Ty::Range) {
            return;
        }
        let (na, nb) = self.declare_pair(&format!("s{i}"), v.ty);
        let mut nv = v.clone();
        let with_len = v.ty.is_arr() || v.ty == Ty::Range;
        if v.a != na {
            if self.owns(v.ty) {
                let new = self.take(&v);
                let filled = self.owned.iter().any(|(n, _)| *n == na);
                self.note_write_var(&na);
                if with_len {
                    self.note_write_var(&nb);
                }
                let len = with_len.then_some((nb.as_str(), v.b.as_str()));
                let code = self.put_code(&na, v.ty, &new, len, filled);
                self.line(&code);
                self.give(&na, v.ty);
            } else {
                self.assign(&na, &v.a);
            }
        }
        nv.a = na;
        if with_len {
            if v.b != nb && !self.owns(v.ty) {
                self.assign(&nb, &v.b);
            }
            nv.b = nb;
        }
        nv.deps.clear();
        nv.elem_lv = false;
        nv.chr_code = None;
        self.vs[i] = nv;
    }

    fn materialize_all(&mut self) {
        for i in 0..self.vs.len() {
            self.mat(i);
        }
    }

    /// Whether the value below the copy that `Dup` at `pc` makes is only popped.
    fn copy_is_dropped(&self, pc: usize) -> bool {
        let mut above = 1usize;
        for q in pc + 1..self.end.min(pc + 64) {
            if above == 0
                && (self.targets.contains(&q)
                    || top_is_dropped(self.chunk, &self.plan.unused_results, q))
            {
                return top_is_dropped(self.chunk, &self.plan.unused_results, q);
            }
            let op = &self.chunk.ops[q];
            if self.targets.contains(&q) || op.jump_target().is_some() {
                return false;
            }
            let (pops, pushes) = op.stack_effect();
            let Some(left) = above.checked_sub(pops) else {
                return false;
            };
            if above == 0 && matches!(op, Op::Dup) {
                // It is read once more.
                return false;
            }
            above = left + pushes;
        }
        false
    }

    /// A value that nobody reads after the jump to `pc` does not get there. Every way to `pc`
    /// agrees on it.
    fn forget_unread(&mut self, pc: usize) {
        if top_is_dropped(self.chunk, &self.plan.unused_results, pc)
            && let Some(top) = self.vs.last_mut()
            && top.ty != Ty::Bot
        {
            *top = V::unit();
        }
    }

    /// `t = a.f; b.f = t` where nothing else reads the temporary `t`: the field's own array goes
    /// back without another holder. The same for a row of a list of lists. Returns the op that
    /// loads `t`.
    fn returns_to_field(&self, pc: usize, t: u16, v: &V) -> Option<usize> {
        let end = match self.chunk.ops.get(pc + 1..self.end.max(pc + 1)) {
            Some([Op::LoadLocal(b), Op::LoadLocal(x), Op::SetField(_), ..])
                if *x == t && *b != t =>
            {
                pc + 4
            }
            Some(
                [
                    Op::LoadLocal(b),
                    Op::LoadLocal(_) | Op::LoadConst(_),
                    Op::LoadLocal(x),
                    Op::IndexSet,
                    ..,
                ],
            ) if *x == t && *b != t => pc + 5,
            _ => return None,
        };
        let returns = v.ty.is_arr()
            && !v.elem_lv
            && v.a == v.arr_field
            && !(pc + 1..end).any(|q| self.targets.contains(&q))
            // The struct that the array goes back to is this one, and no copy of it.
            && !self.marks.is_some_and(|marks| {
                marks.share.contains(&(pc + 1)) || marks.detach.contains(&(pc + 1))
            })
            && self.owners_of(&[v]).is_empty()
            && !slot_live_after(self.chunk, end, t, self.end, self.nslots);
        returns.then_some(end - 2)
    }

    fn materialize_dep(&mut self, slot: u16) {
        for i in 0..self.vs.len() {
            if self.reads_slot(&self.vs[i], slot) {
                self.mat(i);
            }
        }
    }

    /// Memory of arrays changes: evaluate pending reads of it. Elements used in place are
    /// handled by [`Marks::detach`].
    fn elems_change(&mut self) {
        for i in 0..self.vs.len() {
            if !self.vs[i].elem_lv && self.reads_slot(&self.vs[i], ELEM_DEP) {
                self.mat(i);
            }
        }
    }

    /// The array fields below `path` are replaced.
    fn forget_field(&mut self, path: &str) {
        self.st.lfield.retain(|_, field| !field.starts_with(path));
        for v in &mut self.vs {
            if v.arr_field.starts_with(path) {
                v.arr_field.clear();
            }
        }
    }

    /// Take the copies that the ownership analysis asked for at `pc`.
    fn apply_marks(&mut self, pc: usize) -> Res<()> {
        let Some(marks) = self.marks else {
            return Ok(());
        };
        let share = marks.share.contains(&pc);
        if !self.live || !(share || marks.detach.contains(&pc)) {
            return Ok(());
        }
        let slots = match &self.chunk.ops[pc] {
            Op::Move(d, _) => vec![*d],
            // The function hands back an object that nothing else holds, except for its result.
            Op::CallMut(..) => vec![],
            _ => op_writes(self.chunk, pc),
        };
        for s in slots {
            let v = self.load_local(s)?;
            if share && self.own_in_place(pc, s, &v) {
                continue;
            }
            if let Some(copy) = self.own_copy(pc, &v, share)? {
                self.store_local(s, copy)?;
            }
        }
        if !matches!(self.chunk.ops[pc], Op::Move(..) | Op::StoreLocal(_))
            && let Some(top) = self.vs.last().cloned()
            // A general value in it has holders of its own.
            && !self.goes_deeper(pc, top.ty)
            && let Some(copy) = self.own_copy(pc, &top, share)?
            && let Some(top) = self.vs.last_mut()
        {
            *top = copy;
        }
        Ok(())
    }

    /// Make local `s` the only holder of its array: a copy only when there is another one.
    fn own_in_place(&mut self, pc: usize, s: u16, v: &V) -> bool {
        let flat = v.ty.is_flat_arr()
            || matches!(v.ty, Ty::ArrStruct(id) if !self.plan.holds_arr(Ty::Struct(id)));
        if !flat || !self.st.held.contains_key(&v.a) {
            return false;
        }
        self.materialize_dep(s);
        self.note_count();
        self.note_slot_write(s, false);
        let (c, parts) = (cap_name(&v.a), self.parts(v.ty));
        self.declare(&c, "int64_t ", "0");
        self.note_write_var(&c);
        let own = format!(
            "({})sup_own({}, {}, &{c}, sizeof({}), {parts})",
            v.ty.cty().trim_end(),
            v.a,
            v.b,
            v.ty.c_elem()
        );
        self.assign(&v.a, &own);
        let s = s as usize;
        self.st.lroot[s] = ALLOC_ROOT + pc as u32;
        self.st.lfield.remove(&s);
        self.st.lcall[s] = None;
        true
    }

    /// A copy of `v` that shares no storage with it (`deep`) or is at least not used in place.
    fn own_copy(&mut self, pc: usize, v: &V, deep: bool) -> Res<Option<V>> {
        let deep = deep && self.plan.holds_arr(v.ty);
        let mut copy = match v.ty {
            Ty::Struct(id) if deep => {
                if !self.plan.copyable(id, &mut Vec::new()) {
                    return self.err("copy of a recursive struct");
                }
                self.eager(v.ty, &format!("sup_dup_s{id}({})", v.a))
            }
            Ty::Opt(part) if deep => {
                if let Part::Struct(id) = part
                    && !self.plan.copyable(id, &mut Vec::new())
                {
                    return self.err("copy of a recursive struct");
                }
                self.eager(v.ty, &format!("sup_dup_{}({})", part.name(), v.a))
            }
            Ty::Struct(_) if v.elem_lv => {
                let new = self.take(v);
                self.eager(v.ty, &new)
            }
            t if deep && t.is_arr() => {
                let copyable = match t {
                    Ty::ArrStruct(id) => self.plan.copyable(id, &mut Vec::new()),
                    _ => true,
                };
                if !copyable {
                    return self.err(format!("copy of {t:?}"));
                }
                let copy = dup_expr(self.plan, t, &v.a, &v.b);
                self.eager_arr(t, &copy, &v.b, ALLOC_ROOT + pc as u32)
            }
            _ => return Ok(None),
        };
        copy.ferr.clone_from(&v.ferr);
        copy.fnone = v.fnone;
        copy.ffails = v.ffails;
        Ok(Some(copy))
    }

    /// Evaluate `expr` into a new variable, which owns the value: for classes that carry memory
    /// `expr` makes a new value or a new hold.
    fn eager(&mut self, ty: Ty, expr: &str) -> V {
        let base = self.fresh("t");
        let (na, _) = self.declare_pair(&base, ty);
        self.assign(&na, expr);
        if self.owns(ty) {
            self.give(&na, ty);
        }
        V::new(ty, na)
    }

    /// A new array value in a variable of its own.
    fn eager_arr(&mut self, ty: Ty, ptr: &str, len: &str, root: u32) -> V {
        let base = self.fresh("t");
        let (pa, pb) = self.declare_pair(&base, ty);
        self.assign(&pa, ptr);
        self.assign(&pb, len);
        self.give(&pa, ty);
        V::arr(ty, pa, pb, root)
    }

    /// The general list `v` for a parameter that is declared as the list of numbers `to`. Nothing
    /// is copied: a function that only reads it gets it lent, another one gets it if nobody else
    /// needs it, and else there is none.
    fn list_of_numbers(&mut self, fi: usize, param: u16, v: &V, to: Ty) -> Option<V> {
        let kind = if to == Ty::ArrF64 { "af" } else { "ai" };
        let kept = self
            .plan
            .owners
            .is_none_or(|owners| owners.keeps(fi, param));
        let given = if kept {
            Some(self.take_owned(v)?)
        } else {
            None
        };
        self.note_count();
        let base = self.fresh("t");
        let (list, len) = self.declare_pair(&base, to);
        self.assign(
            &list,
            &match given {
                Some(own) => format!("sup_unbox_{kind}({own}, &{len})"),
                None => format!("sup_lend_{kind}({}, &{len})", v.a),
            },
        );
        self.note_write_var(&len);
        self.give(&list, to);
        Some(V::arr(to, list, len, UNKNOWN_ROOT))
    }

    /// The list of empty lists `v` as one of the class `to`, if that is a list of lists.
    fn with_rows(&mut self, v: V, to: Ty) -> V {
        if v.ty != Ty::ArrEmpties || to == Ty::ArrEmpties || !to.is_nested_arr() {
            return v;
        }
        if to != Ty::ArrAI {
            let rows = dup_expr(self.plan, v.ty, &v.a, &v.b);
            let rows = retyped(to, &rows);
            return self.eager_arr(to, &rows, &v.b, UNKNOWN_ROOT);
        }
        // The same memory with another name for its class.
        for slot in &v.deps {
            let class = self.st.locals.get(*slot as usize);
            if class == Some(&Ty::ArrEmpties) && v.a == names(&format!("l{slot}"), to).0 {
                self.rows_are(*slot, to);
            }
        }
        V { ty: to, ..v }
    }

    /// The list of empty lists in slot `s` is one of class `to`, which is stored in the same way.
    fn rows_are(&mut self, s: u16, to: Ty) {
        self.st.locals[s as usize] = to;
        let (list, _) = names(&format!("l{s}"), to);
        if self.st.held.contains_key(&list) {
            self.st.held.insert(list, to);
        }
    }

    /// `v`, or what `[]` is as a row of a list of class `rows`.
    fn as_row(&mut self, v: V, rows: Ty) -> V {
        match rows.elem() {
            Some(row) if row.is_arr() && v.ty == Ty::ArrEmpty => {
                self.eager_arr(row, "nullptr", "0", UNKNOWN_ROOT)
            }
            _ => v,
        }
    }

    /// Evaluate `expr`, which is part of a value that `from` reads: the new variable borrows.
    fn lend(&mut self, ty: Ty, expr: &str, from: &[&V]) -> V {
        let base = self.fresh("t");
        let (na, _) = self.declare_pair(&base, ty);
        self.assign(&na, expr);
        let mut v = V::new(ty, na);
        self.lent_by(&mut v, from);
        v
    }

    fn lent_by(&mut self, v: &mut V, from: &[&V]) {
        let mut deps = vec![ELEM_DEP];
        for f in from {
            deps = merge_deps(&deps, &f.deps);
            for id in idents(&f.a) {
                if let Some((_, more)) = self.lent.get(id) {
                    deps = merge_deps(&deps, more);
                }
            }
        }
        let owners = self.owners_of(from);
        self.lent.insert(v.a.clone(), (owners, deps.clone()));
        v.deps = deps;
    }

    /// A by-value parameter that the body writes belongs to the body.
    fn note_param_write(&mut self, s: u16) {
        let s = s as usize;
        if self.fi.is_none()
            || self.is_mut_param_slot(s)
            || self.is_replaced(s)
            || !self.plan.insts[self.inst]
                .params
                .get(s)
                .is_some_and(|t| self.owns(*t))
        {
            return;
        }
        self.param_own_changed |= self.param_own.insert(s as u16);
    }

    fn snapshot(&self) -> State {
        let mut s = self.st.clone();
        s.stack = self.vs.iter().map(|v| v.ty).collect();
        s.skey = self.vs.iter().map(|v| v.sconst).collect();
        s.sroot = self.vs.iter().map(|v| v.root).collect();
        s.tells = self.vs.last().and_then(|top| self.told(top));
        s
    }

    /// The optional variables that have a value where `v` is true, and where it is false.
    fn told(&self, v: &V) -> Option<Tells> {
        let locals = self.st.locals.iter().enumerate();
        let all = || {
            let all = locals.clone().filter(|(_, ty)| matches!(ty, Ty::Opt(_)));
            all.map(|(i, _)| i as u16).collect::<BTreeSet<u16>>()
        };
        if v.ty != Ty::Bool || all().is_empty() {
            return None;
        }
        let mut tells = v.tells.as_deref().cloned().unwrap_or_default();
        tells.yes.extend(&self.st.there);
        tells.no.extend(&self.st.there);
        // The other case does not come up.
        match v.cst {
            Some(Cst::B(true)) => tells.no = all(),
            Some(Cst::B(false)) => tells.yes = all(),
            _ => {}
        }
        Some(tells)
    }

    /// Variable `slot` gets another value.
    fn not_told(&mut self, slot: u16) {
        self.st.there.remove(&slot);
        for v in &mut self.vs {
            if let Some(tells) = &mut v.tells {
                let tells = Rc::make_mut(tells);
                tells.yes.remove(&slot);
                tells.no.remove(&slot);
            }
        }
    }

    fn set_state(&mut self, s: State) {
        self.vs.clear();
        for (d, ty) in s.stack.iter().enumerate() {
            if *ty == Ty::ArrEmpty {
                self.vs.push(V::empty_arr());
                continue;
            }
            let (a, b) = self.canon(d, *ty);
            let mut v = V::new(*ty, a);
            if ty.is_arr() || *ty == Ty::Range {
                v.b = b;
                v.root = s.sroot.get(d).copied().unwrap_or(UNKNOWN_ROOT);
            }
            v.sconst = s.skey.get(d).copied().flatten();
            if d + 1 == s.stack.len() {
                v.tells = s.tells.clone().map(Rc::new);
            }
            self.vs.push(v);
        }
        self.st = s;
        self.st.tells = None;
        self.st.stack.clear();
        self.st.skey.clear();
        self.st.sroot.clear();
    }

    // ----- coercions --------------------------------------------------------------------

    /// Expression for `v` as numeric class `to` (`I64`, `F64`, `Bool`).
    fn conv(&self, v: &V, to: Ty) -> Res<String> {
        Ok(match (v.ty, to) {
            (a, b) if a == b => v.a.clone(),
            (Ty::I64, Ty::F64) | (Ty::Bool, Ty::F64) => format!("((double)({}))", v.a),
            (Ty::Bool, Ty::I64) => format!("((int64_t)({}))", v.a),
            (Ty::F64, Ty::I64) => format!("sup_to_i64({})", v.a),
            (Ty::I64, Ty::Bool) => format!("(({}) != 0)", v.a),
            (Ty::F64, Ty::Bool) => "true".into(),
            (Ty::Dyn, Ty::I64) => format!("super_as_i({})", v.a),
            (Ty::Dyn, Ty::F64) => format!("super_as_f({})", v.a),
            _ => return self.err(format!("cannot convert {:?} to {:?}", v.ty, to)),
        })
    }

    fn truthy(&self, v: &V) -> Res<String> {
        Ok(match v.ty {
            Ty::Bool => v.a.clone(),
            Ty::I64 => format!("(({}) != 0)", v.a),
            // Only `none`, `false` and the integer 0 count as false.
            Ty::F64 | Ty::Str | Ty::ArrEmpty => "true".into(),
            t if t.is_arr() => "true".into(),
            Ty::Unit => "false".into(),
            Ty::Dyn => format!("(super_truthy({}) != 0)", v.a),
            t => return self.err(format!("truthiness of {t:?}")),
        })
    }

    /// Code converting the boxed `SuperVal` variable `src` into the C variable(s) of `base`
    /// at class `to`, which was declared for it. Classes that carry memory take `src` over.
    /// `held` lists the locals that hold something before and after.
    fn unbox_local(&mut self, src: &str, slot: u16, to: Ty, held: &mut Holders) -> Res<String> {
        let (a, b) = self.declare_pair(&format!("l{slot}"), to);
        self.note_write_var(&a);
        self.note_count();
        let new = match to {
            Ty::I64 => format!("super_as_i({src})"),
            Ty::F64 => format!("super_as_f({src})"),
            Ty::Bool => format!("(super_truthy({src}) != 0)"),
            Ty::Str => format!("sup_unbox_str({src})"),
            Ty::ArrI64 => format!("sup_unbox_ai({src}, &{b})"),
            Ty::ArrF64 => format!("sup_unbox_af({src}, &{b})"),
            Ty::ArrN(num) => format!("sup_unbox_{}({src}, &{b})", list_name(num)),
            t => return self.err(format!("boxed value cannot be unboxed into {t:?}")),
        };
        let filled = held.contains_key(&a);
        let len = to.is_arr().then_some((b.as_str(), b.as_str()));
        let mut code = self.put_code(&a, to, &new, len, filled);
        code.push(' ');
        if to.is_arr() {
            self.note_write_var(&b);
            let c = cap_name(&a);
            self.declare(&c, "int64_t ", "0");
            self.note_write_var(&c);
            let _ = write!(code, "{c} = {b}; ");
        }
        if let Some(reset) = self.reset_len(&a) {
            code.push_str(&reset);
            code.push(' ');
        }
        if self.owns(to) {
            held.insert(a, to);
        }
        Ok(code)
    }

    /// Code that puts the value of `base` (class `from`) into its boxed variable as well.
    fn box_into(&mut self, base: &str, from: Ty, held: &mut Holders) -> Res<String> {
        let (a, mut n) = names(base, from);
        if from.is_arr() && base.starts_with('l') {
            // A variable that nothing reads any more has no list, but still its length.
            n = format!("({a} ? {n} : 0)");
        }
        // The list goes with its value: what is left behind has none to let go of.
        let gives = matches!(from, Ty::ArrI64 | Ty::ArrF64)
            && (base.starts_with('s') || held.contains_key(&a));
        let boxed = match from {
            Ty::Unit => "SUPER_NULL".into(),
            Ty::ArrEmpty => "super_arr(super_arr_alloc(0))".into(),
            Ty::Str => format!("super_str(sup_hold_text({a}))"),
            t if t.is_scalar() => box_expr_of(t, &a),
            Ty::ArrI64 | Ty::ArrF64 if gives => {
                let class = if from == Ty::ArrF64 { "af" } else { "ai" };
                format!("sup_give_{class}({a}, {n})")
            }
            Ty::ArrI64 | Ty::ArrF64 => box_list(from, &a, &n),
            t => {
                let v = V::arr(t, a.clone(), n, UNKNOWN_ROOT);
                self.box_given(&v)?
            }
        };
        self.note_count();
        let (dst, _) = self.declare_pair(base, Ty::Dyn);
        self.note_write_var(&dst);
        let filled = base.starts_with('l') && held.insert(dst.clone(), Ty::Dyn).is_some();
        let mut code = self.put_code(&dst, Ty::Dyn, &boxed, None, filled);
        code.push(' ');
        if gives {
            let _ = write!(code, "{a} = nullptr; ");
            self.note_write_var(&a);
        }
        Ok(code)
    }

    // ----- merging states at labels -----------------------------------------------------

    /// Emit conversions so `from` matches the (wider) `to` state at a merge point.
    fn coerce_to(&mut self, at: usize, from: &State, to: &State) -> Res<(String, State)> {
        if from.stack.len() != to.stack.len() {
            return self.err(format!(
                "stack depth mismatch at merge ({} vs {})",
                from.stack.len(),
                to.stack.len()
            ));
        }
        let joined_iters = join_iters(&from.iters, &to.iters)?;
        let mut code = String::new();
        let mut cur = from.clone();
        cur.iters = joined_iters;
        for i in 0..from.locals.len() {
            // Elsewhere the local is a copy, so it needs a variable from here on.
            if let Some(elem) = &from.lelem[i]
                && to.lelem[i].as_ref() != Some(elem)
            {
                cur.lelem[i] = None;
                if slot_live_after(self.chunk, at, i as u16, self.end, self.nslots) {
                    let ty = from.locals[i];
                    self.note_param_write(i as u16);
                    let (dst, _) = self.declare_pair(&format!("l{i}"), ty);
                    let owns = self.owns(ty);
                    let new = if owns {
                        self.note_count();
                        self.hold_expr(ty, &elem.a)
                    } else {
                        elem.a.clone()
                    };
                    let filled = cur.held.contains_key(&dst);
                    code.push_str(&self.put_code(&dst, ty, &new, None, filled));
                    code.push(' ');
                    self.note_write_var(&dst);
                    if owns {
                        cur.held.insert(dst, ty);
                    }
                }
            }
        }
        for i in 0..from.locals.len() {
            if from.locals[i] == Ty::I64 && to.locals[i] == Ty::F64 {
                let (src, _) = names(&format!("l{i}"), Ty::I64);
                let (dst, _) = self.declare_pair(&format!("l{i}"), Ty::F64);
                self.declare_pair(&format!("l{i}"), Ty::I64);
                let _ = write!(code, "{dst} = (double){src}; ");
                self.note_write_var(&dst);
                cur.locals[i] = Ty::F64;
                cur.lcst[i] = None;
                cur.llin[i] = None;
            }
        }
        for i in 0..from.locals.len() {
            if from.locals[i] == Ty::ArrEmpty && to.locals[i].is_arr() {
                let ty = to.locals[i];
                let (p, n, c) = self.declare_arr_vars(&format!("l{i}"), ty);
                let filled = cur.held.remove(&p).is_some();
                code.push_str(&self.put_code(&p, ty, "nullptr", Some((&n, "0")), filled));
                let _ = write!(code, " {c} = 0; ");
                for v in [&p, &n, &c] {
                    self.note_write_var(v);
                }
                cur.locals[i] = to.locals[i];
                cur.lcst[i] = None;
                cur.llin[i] = None;
            }
        }
        for i in 0..from.locals.len() {
            let ty = to.locals[i];
            if from.locals[i] != Ty::ArrEmpties || ty == Ty::ArrEmpties || !ty.is_nested_arr() {
                continue;
            }
            let base = format!("l{i}");
            let (src, len) = names(&base, Ty::ArrEmpties);
            let (p, n, c) = self.declare_arr_vars(&base, ty);
            let holds = cur.held.remove(&src).is_some();
            if p != src {
                let rows = match holds {
                    true => src.clone(),
                    false => self.hold_expr(Ty::ArrEmpties, &src),
                };
                let filled = cur.held.remove(&p).is_some();
                let rows = retyped(ty, &rows);
                code.push_str(&self.put_code(&p, ty, &rows, Some((&n, &len)), filled));
                let _ = write!(code, " {c} = {n}; ");
                for v in [&p, &n, &c] {
                    self.note_write_var(v);
                }
                if holds {
                    let _ = write!(code, "{src} = nullptr; ");
                    self.note_write_var(&src);
                }
            }
            if holds || p != src {
                cur.held.insert(p, ty);
            }
            cur.locals[i] = ty;
            cur.lcst[i] = None;
            cur.llin[i] = None;
        }
        for i in 0..from.locals.len() {
            let (ty, Ty::Opt(part)) = (from.locals[i], to.locals[i]) else {
                continue;
            };
            if ty != Ty::Unit && ty != part.ty() {
                continue;
            }
            let base = format!("l{i}");
            let (src, _) = names(&base, ty);
            let (dst, _) = self.declare_pair(&base, to.locals[i]);
            let read = slot_live_after(self.chunk, at, i as u16, self.end, self.nslots);
            let has = ty != Ty::Unit && read;
            let holds = cur.held.remove(&src).is_some();
            let new = match has {
                true if holds || !self.owns(ty) => src.clone(),
                true => self.hold_expr(ty, &src),
                false => String::new(),
            };
            let new = match has {
                true => format!("({}){{true, {new}}}", to.locals[i].cty().trim_end()),
                false => to.locals[i].zero_expr().into_owned(),
            };
            let filled = cur.held.contains_key(&dst);
            code.push_str(&self.put_code(&dst, to.locals[i], &new, None, filled));
            code.push(' ');
            self.note_write_var(&dst);
            if holds {
                if !has {
                    code.push_str(&self.drop_code(ty, &src, ""));
                }
                let _ = write!(code, " {src} = {}; ", ty.zero_expr());
                self.note_write_var(&src);
            }
            if self.owns(to.locals[i]) {
                cur.held.insert(dst, to.locals[i]);
            }
            cur.locals[i] = to.locals[i];
            if has {
                cur.there.insert(i as u16);
            }
            cur.lcst[i] = None;
            cur.llin[i] = None;
        }
        for i in 0..from.locals.len() {
            if to.locals[i] == Ty::Dyn && from.locals[i].has_boxed_form() {
                let ty = from.locals[i];
                let base = format!("l{i}");
                let (src, n) = names(&base, ty);
                // Nobody reads it: no value is made.
                let read = slot_live_after(self.chunk, at, i as u16, self.end, self.nslots);
                let kept = if read { ty } else { Ty::Unit };
                // On the other ways a general argument is still the one that the caller passed.
                let passed = self.plan.insts[self.inst].params.get(i);
                if self.fi.is_some() && passed == Some(&Ty::Dyn) {
                    self.note_param_write(i as u16);
                }
                code.push_str(&self.box_into(&base, kept, &mut cur.held)?);
                let named = ty != Ty::Unit && ty != Ty::ArrEmpty;
                if named && cur.held.remove(&src).is_some() {
                    code.push_str(&self.drop_code(ty, &src, &n));
                    let _ = write!(code, " {src} = {}; ", ty.zero_expr());
                    self.note_write_var(&src);
                }
                cur.locals[i] = to.locals[i];
                cur.there.remove(&(i as u16));
                cur.lcst[i] = None;
                cur.llin[i] = None;
                cur.lroot[i] = UNKNOWN_ROOT;
            }
        }
        for d in 0..from.stack.len() {
            if to.stack[d] == Ty::Dyn && from.stack[d].has_boxed_form() {
                let boxed = self.box_into(&format!("s{d}"), from.stack[d], &mut cur.held)?;
                code.push_str(&boxed);
                cur.stack[d] = Ty::Dyn;
            }
            if let Ty::Opt(part) = to.stack[d]
                && (from.stack[d] == Ty::Unit || from.stack[d] == part.ty())
            {
                let (src, _) = self.canon(d, from.stack[d]);
                let (dst, _) = self.declare_pair(&format!("s{d}"), to.stack[d]);
                let new = match from.stack[d] {
                    Ty::Unit => to.stack[d].zero_expr().into_owned(),
                    ty => {
                        let value = match self.owns(ty) {
                            true => self.hold_expr(ty, &src),
                            false => src,
                        };
                        format!("({}){{true, {value}}}", to.stack[d].cty().trim_end())
                    }
                };
                self.note_count();
                let _ = write!(code, "{dst} = {new}; ");
                self.note_write_var(&dst);
                cur.stack[d] = to.stack[d];
            }
            if from.stack[d] == Ty::ArrEmpties
                && to.stack[d] != from.stack[d]
                && to.stack[d].is_nested_arr()
            {
                let (src, len) = self.canon(d, from.stack[d]);
                let (p, n) = self.declare_pair(&format!("s{d}"), to.stack[d]);
                cur.stack[d] = to.stack[d];
                if p == src {
                    continue;
                }
                let rows = retyped(to.stack[d], &self.hold_expr(from.stack[d], &src));
                let _ = write!(code, "{p} = {rows}; {n} = {len}; ");
                self.note_count();
                self.note_write_var(&p);
                self.note_write_var(&n);
            }
            if from.stack[d] == Ty::ArrEmpty && to.stack[d].is_arr() {
                let (p, n) = self.declare_pair(&format!("s{d}"), to.stack[d]);
                let _ = write!(code, "{p} = nullptr; {n} = 0; ");
                self.note_write_var(&p);
                self.note_write_var(&n);
                cur.stack[d] = to.stack[d];
            }
            if from.stack[d] == Ty::I64 && to.stack[d] == Ty::F64 {
                let (src, _) = names(&format!("s{d}"), Ty::I64);
                let (dst, _) = self.declare_pair(&format!("s{d}"), Ty::F64);
                self.declare_pair(&format!("s{d}"), Ty::I64);
                let _ = write!(code, "{dst} = (double){src}; ");
                self.note_write_var(&dst);
                cur.stack[d] = Ty::F64;
            }
            // A value that has no variable of this class beyond the merge ends here.
            if from.stack[d] != to.stack[d] && self.owns(from.stack[d]) {
                let (a, n) = self.canon(d, from.stack[d]);
                code.push_str(&self.drop_code(from.stack[d], &a, &n));
                code.push(' ');
            }
        }
        Ok((code, cur))
    }

    fn record_arrival(&mut self, pc: usize, s: State) -> Res<()> {
        match self.next_target.get_mut(&pc) {
            Some(e) => {
                let (chunk, end, nslots) = (self.chunk, self.end, self.nslots);
                let read = |i| slot_live_after(chunk, pc, i as u16, end, nslots);
                let j = e.join(
                    &s,
                    read,
                    top_is_dropped(chunk, &self.plan.unused_results, pc),
                )?;
                *e = j;
            }
            None => {
                self.next_target.insert(pc, s);
            }
        }
        Ok(())
    }

    /// Fallthrough arrival at `pc`: coerce the live state toward the merge state.
    fn arrive_fallthrough(&mut self, pc: usize) -> Res<()> {
        self.settled(pc)?;
        self.forget_unread(pc);
        self.materialize_all();
        self.flush();
        let (drops, emptied) = self.leftovers();
        if !drops.is_empty() {
            self.line(drops.trim_end());
        }
        for name in &emptied {
            self.st.held.remove(name);
        }
        let snap = self.snapshot();
        let (code, cur) = match self.target_state.get(&pc).cloned() {
            Some(t) => self.coerce_to(pc, &snap, &t)?,
            None => (String::new(), snap),
        };
        if !code.is_empty() {
            let code = code.trim_end().to_string();
            self.line(&code);
        }
        // Reflect coerced types in the live state / stack.
        for (d, ty) in cur.stack.iter().enumerate() {
            if self.vs[d].ty != *ty {
                let (a, b) = self.canon(d, *ty);
                let mut v = V::new(*ty, a);
                if ty.is_arr() || *ty == Ty::Range {
                    v.b = b;
                }
                self.vs[d] = v;
            }
        }
        self.record_arrival(pc, cur.clone())?;
        let mut st = cur;
        st.stack.clear();
        st.skey.clear();
        st.sroot.clear();
        st.tells = None;
        self.st = st;
        Ok(())
    }

    fn enter_label(&mut self, pc: usize) -> Res<()> {
        if self.live {
            self.arrive_fallthrough(pc)?;
        }
        let st = self
            .target_state
            .get(&pc)
            .cloned()
            .or_else(|| self.next_target.get(&pc).cloned());
        self.owned.clear();
        self.popped.clear();
        match st {
            Some(s) => {
                self.set_state(s);
                self.live = true;
                for v in &self.vs {
                    if self.owns(v.ty) {
                        self.owned.push((v.a.clone(), v.ty));
                    }
                }
            }
            None => self.live = false,
        }
        self.out.push_str(&format!("  L_{pc}:;\n"));
        Ok(())
    }

    /// Where branches meet, a value on the stack is only a value: one that may be missing is a
    /// general value from there on.
    fn settled(&mut self, pc: usize) -> Res<()> {
        let keep = self.vs.len()
            - usize::from(top_is_dropped(self.chunk, &self.plan.unused_results, pc))
                .min(self.vs.len());
        while let Some(at) = self.vs[..keep].iter().position(|v| !v.ferr.is_empty()) {
            let v = self.vs[at].clone();
            match self.as_optional(&v) {
                Some(made) => {
                    for old in self.vs.iter_mut().filter(|old| old.ferr == v.ferr) {
                        *old = made.clone();
                    }
                }
                None => _ = self.settle_status(&v)?,
            }
        }
        Ok(())
    }

    /// The result `v` of a call that may have failed becomes a general value, which also says
    /// that, wherever it is on the stack.
    fn settle_status(&mut self, v: &V) -> Res<V> {
        let mut value = v.clone();
        value.ferr.clear();
        let absent = self.take(&V::new(Ty::Str, v.ferr.clone()));
        let value = if matches!(v.ty, Ty::Unit | Ty::Top) {
            "SUPER_NULL".to_string()
        } else {
            self.part(&value)?
        };
        let both = format!("({} ? sup_absent({absent}) : {value})", v.ferr);
        let made = self.eager(Ty::Dyn, &both);
        for old in self.vs.iter_mut().filter(|old| old.ferr == v.ferr) {
            *old = made.clone();
        }
        Ok(made)
    }

    /// Jumps to `t` where `c` is `when`, which is what `cond` tests. Each side knows more about the
    /// optional variables.
    fn branch(&mut self, pc: usize, t: usize, c: &V, when: bool, cond: String) -> Res<()> {
        let tells = c.tells.as_deref().cloned().unwrap_or_default();
        let (there, here) = match when {
            true => (tells.yes, tells.no),
            false => (tells.no, tells.yes),
        };
        let before = self.st.there.clone();
        self.st.there.extend(there);
        self.emit_jump(pc, t, Some(cond))?;
        self.st.there = before;
        self.st.there.extend(here);
        Ok(())
    }

    /// Jump (optionally conditional) to `t` after spilling the stack.
    fn emit_jump(&mut self, pc: usize, t: usize, cond: Option<String>) -> Res<()> {
        // `JumpIfFalse` after a test for an error leads to where there is none.
        if !matches!(self.chunk.ops[pc], Op::JumpIfFalse(_)) {
            self.settled(t)?;
        }
        // The condition may read what is released or moved first.
        let cond = match cond {
            Some(c) if !self.owned.is_empty() || self.vs.iter().any(|v| self.owns(v.ty)) => {
                Some(self.eager(Ty::Bool, &c).a)
            }
            c => c,
        };
        self.popped.clear();
        // The code after a jump that is not taken may still read what the target does not.
        let mut read_here = None;
        if cond.is_some()
            && top_is_dropped(self.chunk, &self.plan.unused_results, t)
            && !top_is_dropped(self.chunk, &self.plan.unused_results, pc + 1)
        {
            self.materialize_all();
            self.flush();
            read_here = self.vs.last().cloned();
        }
        self.forget_unread(t);
        self.materialize_all();
        // What only the target gives up is released on the way there (`leftovers`).
        if read_here.is_none() {
            self.flush();
        }
        if self.loops.iter().any(|f| f.head == t) {
            return self.err("irregular loop back-edge");
        }
        // Only the loops that this jump leaves end early.
        for f in &mut self.loops {
            if !(t > f.head && t <= f.close) {
                f.early_exit = true;
            }
        }
        let (mut code, emptied) = self.leftovers();
        let mut snap = self.snapshot();
        for name in &emptied {
            snap.held.remove(name);
        }
        let (coerce, cur) = match self.target_state.get(&t).cloned() {
            Some(ts) => self.coerce_to(t, &snap, &ts)?,
            None => (String::new(), snap),
        };
        code.push_str(&coerce);
        self.record_arrival(t, cur)?;
        if let (Some(top), Some(read)) = (self.vs.last_mut(), read_here) {
            *top = read;
        }
        match cond {
            None => {
                if !code.is_empty() {
                    let c = code.trim_end().to_string();
                    self.line(&c);
                }
                self.line(&format!("goto L_{t};"));
                self.live = false;
            }
            Some(c) => {
                if code.is_empty() {
                    self.line(&format!("if ({c}) goto L_{t};"));
                } else {
                    self.line(&format!("if ({c}) {{ {code}goto L_{t}; }}"));
                }
            }
        }
        Ok(())
    }

    // ----- constants & locals -----------------------------------------------------------

    fn const_v(&mut self, pc: usize, c: u32) -> Res<V> {
        match self.chunk.consts.get(c as usize) {
            Some(Value::Int(n)) => Ok(V::from_cst(Cst::I(*n))),
            Some(Value::Float(f)) => Ok(V::from_cst(Cst::F(*f))),
            Some(Value::Bool(b)) => Ok(V::from_cst(Cst::B(*b))),
            Some(Value::Str(_)) => {
                let mut v = V::new(Ty::Str, format!("SUPER_STR_{c}"));
                v.sconst = Some(c);
                Ok(v)
            }
            Some(Value::Null | Value::Optional(None)) => Ok(V::unit()),
            Some(Value::Array(elems))
                if !elems.is_empty() && elems.iter().all(|v| matches!(v, Value::Int(_))) =>
            {
                // Mutable copy of the comptime table (LUT stays read-only in `.rodata`).
                let n = elems.len();
                let v = self.alloc_array(pc, Ty::ArrI64, Some(n), &format!("{n}LL"), false)?;
                self.line(&format!(
                    "memcpy({}, SUPER_LUT_{c}, {n} * sizeof(int64_t));",
                    v.a
                ));
                Ok(v)
            }
            other => self.err(format!("unsupported constant {other:?}")),
        }
    }

    /// `LoadLocal` at `pc`: the last read of a variable passes its hold on.
    fn read_local(&mut self, pc: usize, s: u16) -> Res<V> {
        if let (Ty::Opt(part), true) = (self.st.locals[s as usize], self.st.there.contains(&s)) {
            let (name, _) = names(&format!("l{s}"), Ty::Opt(part));
            if self.plan.analysis.takes_local(pc) && self.st.held.contains_key(&name) {
                // The last read: what is in it goes on, not a copy.
                self.take_from_optional(s, part);
            }
        }
        if matches!(self.st.locals[s as usize], Ty::Opt(_))
            && !self.st.there.contains(&s)
            && self.changed_slots.contains(&s)
            && self.goes_into(pc)
        {
            self.make_whole(s)?;
        }
        let mut v = self.load_local(s)?;
        v.step = Some(Step::Slot(s));
        if matches!(v.ty, Ty::Dyn | Ty::Struct(_) | Ty::ArrStruct(_)) {
            v.place = Some(Rc::new(Place::of(Root::Slot(s))));
        }
        let kept = self.is_mut_param_slot(s as usize) && v.ty != Ty::Dyn
            || !self.plan.analysis.takes_local(pc)
            || !self.st.held.contains_key(&v.a);
        let mut elems = self.st.lelem.iter().flatten();
        if !kept && self.owns(v.ty) && !elems.any(|e| self.touches(&e.a, &v.a)) {
            self.give(&v.a, v.ty);
            // Parts of it that wait on the stack are only lent: it stays until they are used.
            for (owners, deps) in self.lent.values_mut() {
                if deps.contains(&s) && !owners.contains(&v.a) {
                    owners.push(v.a.clone());
                }
            }
        }
        Ok(v)
    }

    fn load_local(&mut self, s: u16) -> Res<V> {
        let su = s as usize;
        if su >= self.nslots {
            return self.err("local slot out of range");
        }
        self.note_slot_read(s);
        if let (Ty::Opt(part), true) = (self.st.locals[su], self.st.there.contains(&s)) {
            if !self.changed_slots.contains(&s) {
                let (name, _) = names(&format!("l{s}"), self.st.locals[su]);
                let mut v = V::new(part.ty(), format!("{name}.v"));
                v.deps = vec![s];
                return Ok(v);
            }
            self.take_from_optional(s, part);
        }
        let ty = self.st.locals[su];
        if let Some(elem) = &self.st.lelem[su] {
            let mut v = V::new(ty, elem.a.clone());
            v.root = elem.root;
            v.deps.clone_from(&elem.deps);
            v.elem_lv = true;
            return Ok(v);
        }
        Ok(match ty {
            Ty::Bot => {
                self.saw_bot = true;
                V::bot()
            }
            Ty::Top => V::top(),
            Ty::Unit => V::unit(),
            Ty::ArrEmpty => {
                let mut v = V::empty_arr();
                v.deps = vec![s];
                v.rmw = Some(s);
                v
            }
            ty => {
                let (a, b) = names(&format!("l{s}"), ty);
                let mut v = V::new(ty, a);
                if ty.is_arr() || ty == Ty::Range {
                    v.b = b;
                }
                if let Some(field) = self.st.lfield.get(&su) {
                    v.arr_field = field.to_string();
                }
                v.from_call = self.st.lcall[su];
                v.deps = vec![s];
                v.rmw = Some(s);
                v.root = self.st.lroot[su];
                v.cst = self.st.lcst[su];
                v.lin = self.st.llin[su].clone();
                if let (Some(c), true) = (v.cst, ty.is_scalar()) {
                    v.a = c.lit();
                    v.deps.clear();
                }
                v
            }
        })
    }

    /// The value of the optional variable `s`, which has one and is changed in place somewhere, moves
    /// to a variable of its own class.
    fn take_from_optional(&mut self, s: u16, part: Part) {
        self.materialize_dep(s);
        let base = format!("l{s}");
        let (from, _) = names(&base, Ty::Opt(part));
        let (to, _) = self.declare_pair(&base, part.ty());
        let value = format!("{from}.v");
        if !self.owns(part.ty()) {
            self.assign(&to, &value);
        } else if self.st.held.contains_key(&from) {
            self.put_local(&to, part.ty(), &value, None);
            self.empty_local(&from, Ty::Opt(part));
        } else {
            self.note_count();
            let own = self.hold_expr(part.ty(), &value);
            self.put_local(&to, part.ty(), &own, None);
        }
        self.st.there.remove(&s);
        self.st.locals[s as usize] = part.ty();
        self.st.lcst[s as usize] = None;
        self.st.llin[s as usize] = None;
        self.st.lroot[s as usize] = 0;
    }

    /// Does the code after `pc` go on to a field or an element of what `pc` reads?
    fn goes_into(&self, pc: usize) -> bool {
        matches!(
            self.chunk.ops.get(pc + 1..pc + 3),
            Some([Op::GetField(_), _] | [Op::LoadLocal(_) | Op::LoadConst(_), Op::IndexGet])
        )
    }

    /// The optional variable `s` is changed in place by code that does not say whether it has a
    /// value: from here on it is a general one.
    fn make_whole(&mut self, s: u16) -> Res<()> {
        self.materialize_dep(s);
        let from = self.load_local(s)?;
        let made = self.general(&from)?;
        self.store_local(s, made)
    }

    /// The result `v` of a call that gave nothing but `none`, if anything, as an optional value.
    fn as_optional(&mut self, v: &V) -> Option<V> {
        let part = Part::of(v.ty).filter(|_| v.fnone && !v.ffails && !v.ferr.is_empty())?;
        let mut value = v.clone();
        value.ferr.clear();
        let own = self.take(&value);
        let ty = Ty::Opt(part);
        let made = format!("({}){{!{}, {own}}}", ty.cty().trim_end(), v.ferr);
        Some(self.eager(ty, &made))
    }

    /// The optional value `v` as the result of a call is: a value next to a status.
    fn with_status(&mut self, v: &V, part: Part) -> V {
        let own = self.take(v);
        let (whole, _) = self.declare_fresh(v.ty);
        self.assign(&whole, &own);
        let status = self.fresh("e");
        self.declare(&status, "const char *", "nullptr");
        self.assign(&status, &format!("{whole}.is ? nullptr : sup_none_msg"));
        let mut made = self.eager(part.ty(), &format!("{whole}.v"));
        (made.ferr, made.fnone) = (status, true);
        made
    }

    fn declare_fresh(&mut self, ty: Ty) -> (String, String) {
        let base = self.fresh("t");
        self.declare_pair(&base, ty)
    }

    fn store_local(&mut self, s: u16, v: V) -> Res<()> {
        self.store_local_at(self.end, s, v)
    }

    /// The `@` list in slot `s` gets another kind of value: callers have to pass a general one.
    fn another_kind<T>(&mut self, s: usize) -> Res<T> {
        let inst = &self.plan.insts[self.inst];
        let passed = (inst.fi, inst.params.clone());
        let mut params = inst.params.clone();
        params[s] = Ty::Dyn;
        self.plan.general_params.insert(passed, params);
        self.plan.inst_changed(self.inst);
        self.err("`@` array parameter gets another kind of value")
    }

    fn store_local_at(&mut self, pc: usize, s: u16, v: V) -> Res<()> {
        let su = s as usize;
        if su >= self.nslots {
            return self.err("local slot out of range");
        }
        // The caller only sees what is written into the array that it passed.
        if self.is_mut_param_slot(su) {
            let passed = self.plan.insts[self.inst].params[su];
            if passed.is_arr() && v.ty == Ty::ArrEmpty {
                return self.replace_list(su);
            }
            if passed.is_arr() && v.ty != passed && v.ty != Ty::Bot {
                return self.another_kind(su);
            }
            if passed == Ty::Dyn && !matches!(v.ty, Ty::Dyn | Ty::Bot | Ty::Top) {
                let new = self.part(&v)?;
                let v = self.eager(Ty::Dyn, &new);
                return self.store_local_at(pc, s, v);
            }
        }
        let mut v = v;
        if self.is_replaced(su) {
            let passed = self.plan.insts[self.inst].params[su];
            if v.ty == Ty::ArrEmpty {
                v = self.eager_arr(passed, "nullptr", "0", UNKNOWN_ROOT);
            } else if v.ty != passed && v.ty != Ty::Bot {
                return self.another_kind(su);
            }
        }
        self.st.lelem[su] = None;
        self.st.lfield.remove(&su);
        self.st.lcall[su] = None;
        match v.ty {
            Ty::Bot => {
                self.saw_bot = true;
                self.st.locals[su] = Ty::Bot;
                self.st.lcst[su] = None;
                self.st.llin[su] = None;
                return Ok(());
            }
            Ty::ArrEmpty => {
                // Statically empty: no C variables; a merge with a typed array re-initializes.
                self.materialize_dep(s);
                self.st.locals[su] = Ty::ArrEmpty;
                self.st.lcst[su] = None;
                self.st.llin[su] = None;
                self.st.lroot[su] = 0;
                self.note_slot_write(s, false);
                return Ok(());
            }
            Ty::Top | Ty::Unit => {
                self.materialize_dep(s);
                self.st.locals[su] = v.ty;
                self.st.lcst[su] = None;
                self.st.llin[su] = None;
                self.note_slot_write(s, false);
                return Ok(());
            }
            _ => {}
        }
        // Preserve array-element lvalues across Dup/StoreLocal/LoadLocal/IndexSet so
        // `arr[i].f = …` stores through `arr[i]` (peer `|*b|`) instead of copy-back. An array
        // that goes away with this statement leaves a copy.
        if v.elem_lv && self.owners_of(&[&v]).is_empty() {
            self.st.locals[su] = v.ty;
            self.st.lcst[su] = None;
            self.st.llin[su] = None;
            self.st.lroot[su] = v.root;
            self.st.lelem[su] = Some(ElemRef {
                a: v.a,
                root: v.root,
                deps: v.deps,
            });
            self.materialize_dep(s);
            self.note_slot_write(s, false);
            return Ok(());
        }
        v.elem_lv = false;
        let ty = v.ty;
        let before = self.st.locals[su];
        let (na, nb) = self.declare_pair(&format!("l{s}"), ty);
        let self_assign = v.a == na && (!(ty.is_arr() || ty == Ty::Range) || v.b == nb);
        if !self_assign {
            self.materialize_dep(s);
        }
        if matches!(ty, Ty::Struct(_) | Ty::Opt(_)) && v.a != na {
            self.forget_field(&format!("{na}."));
        }
        let is_param_arr = self.fi.is_some()
            && su < self.plan.insts[self.inst].params.len()
            && ty.is_arr()
            && self.mut_param.get(su).copied().unwrap_or(false);
        // Same-root writeback (`dst = sys_be32_put(dst, …)`) keeps the
        // param's identity even when the C pointer expression was rematerialized.
        if is_param_arr && v.a != na && v.root != su as u32 + 1 && v.root != self.st.lroot[su] {
            return self.replace_list(su);
        }
        // Drop C writes into locals that are never read again (statement temps after
        // in-place `SetField` / CallMut elem write-backs used to copy `Body` / re-bind
        // `bodies` pointers into dead `s0` / `l36` slots).
        let dead = (ty.is_struct() || ty.is_arr())
            && pc < self.end
            // The caller reads its `@` arguments after the call.
            && !self.mut_param.get(su).copied().unwrap_or(false)
            && !self.is_replaced(su)
            && !slot_live_after(self.chunk, pc + 1, s, self.end, self.nslots);
        if self_assign {
            // The value is back where it came from.
            self.owned.retain(|(name, _)| *name != na);
        } else {
            if !dead && is_param_arr {
                // The same array: the caller's variable keeps it.
                self.assign(&nb, &v.b);
            } else if !dead {
                self.note_param_write(s);
                let new = self.take(&v);
                let len = (ty.is_arr() || ty == Ty::Range).then_some(v.b.as_str());
                if self.owns(ty) {
                    self.put_local(&na, ty, &new, len);
                    if self.is_static(&v) {
                        self.st.held.remove(&na);
                    }
                } else {
                    self.assign(&na, &new);
                    if let Some(len) = len {
                        self.assign(&nb, len);
                    }
                }
                if ty.is_arr() {
                    // Spare capacity is only ever carried by a freshly grown array; every other
                    // store (aliases, call results, literals) is `cap == len`.
                    let cn = cap_name(&na);
                    self.declare(&cn, "int64_t ", "0");
                    let src = if v.c.is_empty() { &v.b } else { &v.c };
                    self.assign(&cn, src);
                }
            }
            self.note_slot_write(s, v.rmw == Some(s));
        }
        // What an optional variable had may have gone over to the new value.
        if matches!(before, Ty::Opt(_)) && before != ty {
            let (old, _) = names(&format!("l{s}"), before);
            if self.st.held.contains_key(&old) {
                let code = self.drop_code(before, &old, "");
                self.line(&code);
                self.empty_local(&old, before);
            }
        }
        self.st.locals[su] = ty;
        self.st.lcst[su] = if ty.is_scalar() { v.cst } else { None };
        self.st.llin[su] = lin_of(&v);
        self.st.lroot[su] = v.root;
        if ty.is_arr() && v.from_call.is_none() && !v.arr_field.is_empty() {
            self.st.lfield.insert(su, v.arr_field.as_str().into());
        }
        if ty.is_arr() {
            self.st.lcall[su] = v.from_call;
        }
        Ok(())
    }

    // ----- arithmetic -------------------------------------------------------------------

    fn num_expr(&self, v: &V, float: bool) -> String {
        if float && v.ty != Ty::F64 {
            format!("((double)({}))", v.a)
        } else if !float && v.ty == Ty::Bool {
            format!("((int64_t)({}))", v.a)
        } else {
            v.a.clone()
        }
    }

    /// A new list with the elements of `a` and then those of `b`, a list of the same class.
    fn add_lists(&mut self, a: &V, b: &V) -> Res<()> {
        self.note_count();
        let (first, second) = (self.eager(Ty::I64, &a.b).a, self.eager(Ty::I64, &b.b).a);
        let n = self.eager(Ty::I64, &format!("({first} + {second})")).a;
        let elem = a.ty.c_elem();
        let room = format!("({})sup_room({n}, sizeof({elem}))", a.ty.cty().trim_end());
        let made = self.eager_arr(a.ty, &room, &n, UNKNOWN_ROOT);
        for (to, from, count) in [
            (made.a.clone(), &a.a, &first),
            (format!("{} + {first}", made.a), &b.a, &second),
        ] {
            if from == "nullptr" {
                continue;
            }
            // An element that holds a list is changed in place, so it needs one of its own.
            let item = match a.ty {
                Ty::ArrStruct(id) if self.plan.holds_arr(Ty::Struct(id)) => {
                    if !self.plan.copyable(id, &mut Vec::new()) {
                        return self.err("copy of a recursive struct");
                    }
                    format!("sup_dup_s{id}(({from})[k])")
                }
                Ty::ArrEmpties => format!("({elem}){{}}"),
                ty if ty.is_nested_arr() => {
                    let row = ty.elem().ok_or("a list of lists")?;
                    let (p, n) = (format!("({from})[k].p"), format!("({from})[k].n"));
                    format!("({elem}){{{}, {n}}}", dup_expr(self.plan, row, &p, &n))
                }
                _ => {
                    self.line(&format!(
                        "if ({count} > 0) memcpy({to}, {from}, (size_t){count} * sizeof({elem}));"
                    ));
                    continue;
                }
            };
            self.line(&format!(
                "for (int64_t k = 0; k < {count}; ++k) ({to})[k] = {item};"
            ));
        }
        let parts = self.parts(a.ty);
        let copied = a.ty.elem().is_some_and(|item| self.plan.holds_arr(item));
        if parts != "NULL" && !copied {
            self.line(&format!("{parts}({}, {n}, 1);", made.a));
        }
        self.push(made);
        Ok(())
    }

    fn binary(&mut self, k: BinK) -> Res<()> {
        let b = self.pop_lazy()?;
        let a = self.pop_lazy()?;
        if a.ty == Ty::Bot || b.ty == Ty::Bot {
            self.saw_bot = true;
            self.vs.push(V::bot());
            return Ok(());
        }
        if k == BinK::Add
            && let Some(s) = a.app
            && a.ty == Ty::Str
            && matches!(b.ty, Ty::Str | Ty::I64 | Ty::F64 | Ty::Bool)
            && self.const_str(&b).is_none_or(|t| !t.is_empty())
        {
            return self.str_append(s, &b);
        }
        let (a, b) = (self.force(a), self.force(b));
        if let Some(test) = self.optional_binary(k, &a, &b) {
            self.push(test);
            return Ok(());
        }
        let (a, b) = (self.whole(a)?, self.whole(b)?);
        let (rows, others) = (a.ty, b.ty);
        let (a, b) = (self.with_rows(a, others), self.with_rows(b, rows));
        // Lists and structs in a text, and comparing them, is what the runtime does.
        let whole = |v: &V| v.ty.is_arr() || v.ty.is_struct() || v.ty == Ty::ArrEmpty;
        let looks = matches!(k, BinK::Eq | BinK::Ne) && whole(&a) && whole(&b);
        let told =
            k == BinK::Add && ((a.ty == Ty::Str && whole(&b)) || (whole(&a) && b.ty == Ty::Str));
        if a.ty == Ty::Dyn || b.ty == Ty::Dyn || looks || told {
            return self.dyn_binary(k, a, b);
        }
        if a.ty == Ty::Str || b.ty == Ty::Str {
            return self.str_binary(k, a, b);
        }
        if k == BinK::Add && a.ty.is_arr() && a.ty == b.ty {
            return self.add_lists(&a, &b);
        }
        if k == BinK::Add && a.ty == Ty::ArrEmpty && b.ty == Ty::ArrEmpty {
            self.push(V::empty_arr());
            return Ok(());
        }
        if k == BinK::Add && (a.ty == Ty::ArrEmpty || b.ty == Ty::ArrEmpty) {
            let list = if a.ty == Ty::ArrEmpty { &b } else { &a }.clone();
            if list.ty.is_arr() {
                let none = V::arr(list.ty, "nullptr", "0", UNKNOWN_ROOT);
                return self.add_lists(&list, &none);
            }
        }
        if !(a.ty.is_num() && b.ty.is_num()) {
            if matches!(k, BinK::Eq | BinK::Ne) && a.ty == Ty::Unit && b.ty == Ty::Unit {
                self.vs.push(V::from_cst(Cst::B(k == BinK::Eq)));
                return Ok(());
            }
            // `null == 1` is false in the VM (no numeric coercion of `null`).
            let unit_vs_num =
                (a.ty == Ty::Unit && b.ty.is_num()) || (a.ty.is_num() && b.ty == Ty::Unit);
            if unit_vs_num && matches!(k, BinK::Eq | BinK::Ne) {
                self.vs.push(V::from_cst(Cst::B(k == BinK::Ne)));
                return Ok(());
            }
            return self.dyn_binary(k, a, b);
        }
        // A `bool` never equals a number, though both are numbers in C.
        if matches!(k, BinK::Eq | BinK::Ne) && (a.ty == Ty::Bool) != (b.ty == Ty::Bool) {
            self.vs.push(V::from_cst(Cst::B(k == BinK::Ne)));
            return Ok(());
        }
        if let (Some(ca), Some(cb)) = (a.cst, b.cst)
            && let Some(r) = fold(k, ca, cb)
        {
            self.vs.push(V::from_cst(r));
            return Ok(());
        }
        let float = a.ty == Ty::F64 || b.ty == Ty::F64;
        let ea = self.num_expr(&a, float);
        let eb = self.num_expr(&b, float);
        let deps = merge_deps(&a.deps, &b.deps);
        let expr = match k {
            BinK::Div if float => format!("({ea} / {eb})"),
            BinK::Div => format!("sup_idiv({ea}, {eb})"),
            BinK::Rem if float => format!("fmod({ea}, {eb})"),
            BinK::Rem => format!("sup_irem({ea}, {eb})"),
            k => format!("({ea} {} {eb})", k.c_op()),
        };
        let ty = if k.is_cmp() {
            Ty::Bool
        } else if float {
            Ty::F64
        } else {
            Ty::I64
        };
        let mut v = V::new(ty, expr);
        v.deps = deps;
        if ty == Ty::I64 {
            let (la, lb) = (lin_of(&a), lin_of(&b));
            v.lin = match k {
                BinK::Add => la.zip(lb).map(|(x, y)| x.add(&y, 1)),
                BinK::Sub => la.zip(lb).map(|(x, y)| x.add(&y, -1)),
                BinK::Mul => match (la, lb, a.cst, b.cst) {
                    (Some(x), _, _, Some(Cst::I(c))) => Some(x.scale(c)),
                    (_, Some(y), Some(Cst::I(c)), _) => Some(y.scale(c)),
                    _ => None,
                },
                _ => None,
            };
        }
        if k == BinK::Add && !k.is_cmp() {
            if let Some(s) = a.rmw
                && !b.deps.contains(&s)
                && b.rmw != Some(s)
            {
                v.rmw = Some(s);
            }
            if v.rmw.is_none()
                && let Some(s) = b.rmw
                && !a.deps.contains(&s)
                && a.rmw != Some(s)
            {
                v.rmw = Some(s);
            }
        }
        self.vs.push(v);
        Ok(())
    }

    /// Operator with a boxed operand: the runtime's `SuperVal` arithmetic (same semantics as
    /// the boxed backend). Comparisons yield a native `bool`, arithmetic a boxed result.
    fn dyn_binary(&mut self, k: BinK, a: V, b: V) -> Res<()> {
        for v in [&a, &b] {
            let simple = v.ty == Ty::Unit || v.ty.is_scalar() || v.ty == Ty::Str;
            let whole = v.ty.is_arr() || v.ty.is_struct() || v.ty == Ty::ArrEmpty;
            if !(v.ty == Ty::Dyn || simple || whole) {
                return self.err(format!("{:?} operand beside a boxed value", v.ty));
            }
        }
        // Whatever is added to a text becomes a part of it.
        let text = k == BinK::Add && (a.ty == Ty::Str || b.ty == Ty::Str && a.ty != Ty::Dyn);
        let (ea, eb) = (self.box_lent(&a)?, self.box_lent(&b)?);
        let f = match k {
            BinK::Add => "super_add",
            BinK::Sub => "super_sub",
            BinK::Mul => "super_mul",
            BinK::Div => "super_div",
            BinK::Rem => "super_rem",
            BinK::Eq => "super_eq",
            BinK::Ne => "super_ne",
            BinK::Lt => "super_lt",
            BinK::Le => "super_le",
            BinK::Gt => "super_gt",
            BinK::Ge => "super_ge",
        };
        self.note_impure();
        let v = if k.is_cmp() {
            self.eager(Ty::Bool, &format!("(super_truthy({f}({ea}, {eb})) != 0)"))
        } else if text {
            self.note_count();
            self.eager(Ty::Str, &format!("sup_unbox_str({f}({ea}, {eb}))"))
        } else {
            self.eager(Ty::Dyn, &format!("{f}({ea}, {eb})"))
        };
        self.push(v);
        Ok(())
    }

    /// `l{s} = l{s} + b`, in place while nobody else holds the text.
    fn str_append(&mut self, s: u16, b: &V) -> Res<()> {
        let (f, arg) = match (&b.chr_code, b.ty) {
            (Some(code), _) => ("ascii", code),
            (None, Ty::Str) => ("s", &b.a),
            (None, Ty::I64) => ("i", &b.a),
            (None, Ty::F64) => ("f", &b.a),
            (None, Ty::Bool) => ("b", &b.a),
            (_, t) => return self.err(format!("string append of {t:?}")),
        };
        self.append(s, f, arg);
        Ok(())
    }

    /// `sup_sapp_{f}` on local `s`; the grown text is on the stack afterwards.
    fn append(&mut self, s: u16, f: &str, arg: &str) {
        // Pending lazy reads of the old value must see it before the buffer grows.
        self.materialize_dep(s);
        self.note_param_write(s);
        self.note_count();
        let (x, _) = self.declare_pair(&format!("l{s}"), Ty::Str);
        let n = format!("{x}n");
        self.declare(&n, "int64_t ", "-1");
        for var in [&x, &n] {
            self.note_write_var(var);
        }
        self.note_slot_write(s, true);
        self.line(&format!("sup_sapp_{f}(&{x}, &{n}, {arg});"));
        self.st.held.insert(x.as_str(), Ty::Str);
        let mut v = V::new(Ty::Str, x);
        v.deps = vec![s];
        v.rmw = Some(s);
        v.app = Some(s);
        self.push(v);
    }

    fn str_binary(&mut self, k: BinK, a: V, b: V) -> Res<()> {
        let empty = |v: &V| {
            v.ty == Ty::Str
                && matches!(v.sconst.and_then(|c| self.chunk.consts.get(c as usize)),
                    Some(Value::Str(t)) if t.is_empty())
        };
        if k == BinK::Add && b.ty == Ty::Str && empty(&a) {
            self.push(b);
            return Ok(());
        }
        if k == BinK::Add && a.ty == Ty::Str && empty(&b) {
            self.push(a);
            return Ok(());
        }
        if k == BinK::Add {
            let fname = match (a.ty, b.ty) {
                (Ty::Str, Ty::Str) => "sup_cat_ss",
                (Ty::Str, Ty::I64) => "sup_cat_si",
                (Ty::Str, Ty::F64) => "sup_cat_sf",
                (Ty::Str, Ty::Bool) => "sup_cat_sb",
                (Ty::I64, Ty::Str) => "sup_cat_is",
                (Ty::F64, Ty::Str) => "sup_cat_fs",
                (Ty::Bool, Ty::Str) => "sup_cat_bs",
                (Ty::Str, Ty::Unit) => {
                    let e = format!("sup_cat_ss({}, \"none\")", a.a);
                    let v = self.eager(Ty::Str, &e);
                    self.vs.push(v);
                    return Ok(());
                }
                (Ty::Unit, Ty::Str) => {
                    let e = format!("sup_cat_ss(\"none\", {})", b.a);
                    let v = self.eager(Ty::Str, &e);
                    self.vs.push(v);
                    return Ok(());
                }
                (x, y) => {
                    return self.err(format!(
                        "string `+` with an unboxable operand ({x:?} + {y:?})"
                    ));
                }
            };
            // A text of our own that nobody reads again grows in place.
            if fname == "sup_cat_ss"
                && let Some(own) = self.take_owned(&a)
            {
                self.line(&format!("sup_push_text(&{own}, {});", b.a));
                self.give(&own, Ty::Str);
                self.vs.push(V::new(Ty::Str, own));
                return Ok(());
            }
            let e = format!("{fname}({}, {})", a.a, b.a);
            let v = self.eager(Ty::Str, &e);
            self.vs.push(v);
            return Ok(());
        }
        if a.ty == Ty::Str && b.ty == Ty::Str {
            let e = match k {
                BinK::Eq => format!("sup_streq({}, {})", a.a, b.a),
                BinK::Ne => format!("(!sup_streq({}, {}))", a.a, b.a),
                k if k.is_cmp() => format!("(sup_strcmp({}, {}) {} 0)", a.a, b.a, k.c_op()),
                _ => return self.err("unsupported string operator"),
            };
            let mut v = V::new(Ty::Bool, e);
            v.deps = merge_deps(&a.deps, &b.deps);
            self.vs.push(v);
            return Ok(());
        }
        match k {
            BinK::Eq => self.vs.push(V::from_cst(Cst::B(false))),
            BinK::Ne => self.vs.push(V::from_cst(Cst::B(true))),
            _ => return self.err("string compared with a non-string"),
        }
        Ok(())
    }

    fn bit_binary(&mut self, op: &Op) -> Res<()> {
        let b = self.pop()?;
        let a = self.pop()?;
        if a.ty == Ty::Bot || b.ty == Ty::Bot {
            self.saw_bot = true;
            self.vs.push(V::bot());
            return Ok(());
        }
        let ok = |t: Ty| matches!(t, Ty::I64 | Ty::Bool);
        if (a.ty == Ty::Dyn || b.ty == Ty::Dyn) && a.ty != Ty::Top && b.ty != Ty::Top {
            let sign = match op {
                Op::BitAnd => "&",
                Op::BitOr => "|",
                Op::BitXor => "^",
                Op::Shl => "<<",
                Op::Shr => ">>",
                _ => ">>>",
            };
            let (ea, eb) = (self.box_lent(&a)?, self.box_lent(&b)?);
            self.note_impure();
            self.line(&format!("super_check_nums(\"{sign}\", {ea}, {eb});"));
            for number in [ea, eb] {
                let v = self.eager(Ty::I64, &format!("super_as_i({number})"));
                self.push(v);
            }
            return self.bit_binary(op);
        }
        if !(ok(a.ty) && ok(b.ty)) {
            return self.err("bit operation on a non-integer");
        }
        let (ea, eb) = (self.num_expr(&a, false), self.num_expr(&b, false));
        let (name, cf): (&str, fn(i64, i64) -> i64) = match op {
            Op::BitAnd => ("&", |x, y| x & y),
            Op::BitOr => ("|", |x, y| x | y),
            Op::BitXor => ("^", |x, y| x ^ y),
            Op::Shl => ("sup_shl", |x, y| ((x as u64) << (y & 63)) as i64),
            Op::Shr => ("sup_shr", |x, y| x >> (y & 63)),
            Op::UShr => ("sup_ushr", |x, y| ((x as u64) >> (y & 63)) as i64),
            _ => return self.err("not a bit op"),
        };
        if let (Some(ca), Some(cb)) = (a.cst, b.cst) {
            self.vs.push(V::from_cst(Cst::I(cf(ca.as_i(), cb.as_i()))));
            return Ok(());
        }
        let expr = if name.starts_with("sup_") {
            format!("{name}({ea}, {eb})")
        } else {
            format!("({ea} {name} {eb})")
        };
        let mut v = V::new(Ty::I64, expr);
        v.deps = merge_deps(&a.deps, &b.deps);
        if matches!(op, Op::Shl)
            && let (Some(l), Some(Cst::I(c))) = (lin_of(&a), b.cst)
            && (0..32).contains(&c)
        {
            v.lin = Some(l.scale(1i64 << c));
        }
        self.vs.push(v);
        Ok(())
    }

    // ----- arrays -----------------------------------------------------------------------

    /// Can array storage leave this frame through its result or an `@` struct parameter?
    fn frame_returns_arrays(&self) -> bool {
        self.plan.holds_arr(self.ret_cur) || self.mut_param_escapes_arr()
    }

    /// Whether an argument has room for an array inside, where one of this frame can be stored.
    fn params_hold_arrays(&self) -> bool {
        self.plan.insts[self.inst].params.iter().any(|t| match t {
            Ty::Struct(_) => self.plan.holds_arr(*t),
            Ty::ArrStruct(id) => self.plan.holds_arr(Ty::Struct(*id)),
            t => t.is_nested_arr(),
        })
    }

    /// `@` value params (copied or pointer-aliased) that carry array fields out.
    fn mut_param_escapes_arr(&self) -> bool {
        if self
            .mut_value_params
            .iter()
            .any(|&(_, t)| self.plan.holds_arr(t))
        {
            return true;
        }
        let params = &self.plan.insts[self.inst].params;
        self.mut_param.iter().enumerate().any(|(i, m)| {
            *m && params
                .get(i)
                .is_some_and(|t| t.is_struct() && self.plan.holds_arr(*t))
        })
    }

    /// A new array of `n_expr` elements, which are zero when `zeroed` and otherwise the
    /// caller's to fill.
    fn alloc_array(
        &mut self,
        pc: usize,
        ty: Ty,
        n_cst: Option<usize>,
        n_expr: &str,
        zeroed: bool,
    ) -> Res<V> {
        ty.elem().ok_or("alloc of non-array")?;
        let cty = ty.c_elem();
        let esz = self.plan.elem_bytes(ty);
        let bytes = n_cst.map(|n| n * esz);
        let in_loop = self
            .loop_pcs
            .get(pc.saturating_sub(self.start))
            .copied()
            .unwrap_or(false);
        // Storage reachable from the result or an `@` parameter outlives this frame.
        let escapes = self.frame_returns_arrays() || self.params_hold_arrays();
        let root = ALLOC_ROOT + pc as u32;
        let mut ops = self.chunk.ops[self.start..self.end].iter();
        let frame_may_grow_arrays = ops.any(|op| match op {
            Op::CallHost(sym, _) => {
                let name = self.interner.resolve(*sym);
                name.strip_prefix("host.").unwrap_or(name) == "sys_arr_push"
            }
            Op::Call(f, 2) => self.is_push_forwarder(*f as usize),
            _ => false,
        });
        // Nothing but the loop that comes next sees a list like the one in `for x in [a, b]`.
        let only_walked = matches!(self.chunk.ops.get(pc + 1), Some(Op::IterBegin));
        if !self.is_module
            && (only_walked || !(escapes || in_loop || frame_may_grow_arrays))
            && self.parts(ty) == "NULL"
            && bytes.is_some_and(|b| b <= STACK_ARRAY_LIMIT_BYTES)
        {
            let n = n_cst.unwrap_or(0).max(1);
            let buf = format!("a{pc}_buf");
            self.bufs
                .insert(buf.clone(), (cty.trim_end().to_string(), n));
            if zeroed {
                self.line(&format!("memset({buf}, 0, {n} * sizeof *{buf});"));
            }
            return Ok(V::arr(ty, buf, n_expr.to_string(), root));
        }
        self.note_count();
        let base = self.fresh("t");
        let (pa, pb) = self.declare_pair(&base, ty);
        self.assign(&pb, n_expr);
        let elem = cty.trim_end();
        let make = if zeroed {
            format!("sup_zeroed({pb}, sizeof({elem}))")
        } else {
            format!("sup_room({pb}, sizeof({elem}))")
        };
        self.assign(&pa, &format!("({}){make}", ty.cty().trim_end()));
        self.give(&pa, ty);
        Ok(V::arr(ty, pa, pb, root))
    }

    fn make_array(&mut self, pc: usize, n: usize) -> Res<()> {
        if n == 0 && self.plan.insts[self.inst].general_lists {
            let list = self.part(&V::empty_arr())?;
            let list = self.eager(Ty::Dyn, &list);
            self.push(list);
            return Ok(());
        }
        if n == 0 {
            self.push(V::empty_arr());
            return Ok(());
        }
        let mut items = self.pop_args(n)?;
        if items.iter().any(|v| v.ty == Ty::Bot) {
            self.saw_bot = true;
            self.vs.push(V::bot());
            return Ok(());
        }
        // `[]` is a row of whatever class the others are.
        let elem = items
            .iter()
            .map(|v| v.ty)
            .reduce(|a, b| match (a, b) {
                (a, b) if a == b => a,
                (Ty::ArrEmpty, row) | (row, Ty::ArrEmpty) if row.is_flat_arr() => row,
                _ => Ty::Top,
            })
            .unwrap_or(Ty::Top);
        if elem.is_flat_arr() {
            for row in items.iter_mut().filter(|row| row.ty == Ty::ArrEmpty) {
                *row = self.eager_arr(elem, "nullptr", "0", UNKNOWN_ROOT);
            }
        }
        let Some(ty) = Ty::grow_of(elem) else {
            if items.iter().any(|v| matches!(v.ty, Ty::Top)) {
                return self.err("a list of values without a class");
            }
            self.note_impure();
            let parts = self.parts_array(&items)?;
            let v = self.eager(Ty::Dyn, &format!("super_arr_lit({parts}, {n})"));
            self.push(v);
            return Ok(());
        };
        let v = self.alloc_array(pc, ty, Some(n), &format!("{n}LL"), false)?;
        for (k, it) in items.iter().enumerate() {
            let e = self.elem_value(ty, it);
            self.line(&format!("{}[{k}] = {e};", v.a));
        }
        self.push(v);
        Ok(())
    }

    /// `val` as an element of a new array of class `arr`, which takes it over.
    fn elem_value(&mut self, arr: Ty, val: &V) -> String {
        let new = self.take(val);
        if arr.is_nested_arr() {
            format!("({}){{{new}, {}}}", arr.c_elem(), val.b)
        } else {
            new
        }
    }

    /// The array in the (pointer, length) pair `pair`, which is part of what `from` reads.
    fn lend_row(&mut self, ty: Ty, pair: &str, from: &[&V]) -> V {
        let base = self.fresh("t");
        let (pa, pb) = self.declare_pair(&base, ty);
        self.assign(&pa, &format!("{pair}.p"));
        self.assign(&pb, &format!("{pair}.n"));
        let mut v = V::arr(ty, pa, pb, UNKNOWN_ROOT);
        self.lent_by(&mut v, from);
        v
    }

    /// Is `v` a local variable itself?
    fn is_variable(&self, v: &V) -> bool {
        v.a.starts_with('l') && self.st.held.contains_key(&v.a)
    }

    /// `v` as a general value that becomes part of another one.
    fn part(&mut self, v: &V) -> Res<String> {
        match v.ty {
            Ty::ArrEmpty => Ok("super_arr(super_arr_alloc(0))".into()),
            _ => self.box_given(v),
        }
    }

    /// `v` as a general value: what its class cannot do is up to general code, which also reports
    /// what no value can do.
    fn general(&mut self, v: &V) -> Res<V> {
        if v.ty == Ty::Dyn {
            return Ok(v.clone());
        }
        if !v.ty.has_boxed_form() && v.ty != Ty::ArrEmpty {
            return self.err(format!("{:?} as a general value", v.ty));
        }
        self.note_impure();
        let made = self.part(v)?;
        Ok(self.eager(Ty::Dyn, &made))
    }

    /// The value `v` of a struct is used as a map. A module variable that is used so is one.
    /// Returns whether the class of the variable has changed by that.
    fn is_table(&mut self, v: &V) -> bool {
        let Some(place) = v.place.as_ref().filter(|place| place.steps.is_empty()) else {
            return false;
        };
        let Root::Global(name) = place.root else {
            return false;
        };
        let Some(global) = self.plan.globals.get_mut(&name.index()) else {
            return false;
        };
        if !matches!(global.ty, Ty::Struct(_)) {
            return false;
        }
        global.ty = Ty::Dyn;
        self.plan.global_changed(name.index());
        self.saw_bot = true;
        true
    }

    /// `parts` in a C array, which is what the functions that make values want.
    fn parts_array(&mut self, parts: &[V]) -> Res<String> {
        if parts.is_empty() {
            return Ok("NULL".into());
        }
        let list = self.fresh("parts");
        self.line(&format!("SuperVal {list}[{}];", parts.len()));
        for (i, part) in parts.iter().enumerate() {
            let e = self.part(part)?;
            self.line(&format!("{list}[{i}] = {e};"));
        }
        Ok(list)
    }

    /// The general value `v`, for a function that changes it and also gets `others`. Only what a
    /// variable or a place gives up is changed where it is: any other part of a value would be
    /// copied for every change, which general code does better.
    fn changed(&mut self, v: &V, others: &[&V]) -> Res<String> {
        if let Some(place) = v.place.clone()
            && let Some(taken) = self.take_out(v, &place, others)?
        {
            return Ok(self.take(&taken));
        }
        // While classes are unknown it is as well: this is not the last time.
        if !self.saw_bot && (v.arr_field == PART_OF || self.lent.contains_key(&v.a)) {
            return self.err("a change inside another general value");
        }
        Ok(self.take(v))
    }

    /// The value `v` out of its `place`, if that gets a new one before anything reads it.
    fn take_out(&mut self, v: &V, place: &Place, others: &[&V]) -> Res<Option<V>> {
        let whole = place.steps.is_empty() && matches!(place.root, Root::Slot(_));
        let depth = self.vs.len() + 1;
        if whole
            || v.ty != Ty::Dyn
            || !(self.plan.analysis).is_replaced(
                self.chunk,
                self.interner,
                place,
                self.pc + 1,
                depth,
            )
        {
            return Ok(None);
        }
        let Some((root, at)) = self.address(place)? else {
            return Ok(None);
        };
        if let Root::Slot(s) = place.root {
            self.settle_refs(self.pc, &root)?;
            self.note_param_write(s);
            self.note_slot_write(s, false);
        }
        self.note_impure();
        self.note_write_var(&root);
        // What keeps the value or its container only for this operand would have it copied.
        let mut keep = self
            .lent
            .get(&v.a)
            .map_or(Vec::new(), |(from, _)| from.clone());
        keep.push(v.a.clone());
        for name in keep.iter().filter(|name| !name.starts_with('l')) {
            let all = self.vs.iter().chain(others.iter().copied());
            if let Some(i) = self.owned.iter().position(|(own, _)| own == name)
                && !{ all }.any(|other| self.refers(other, name))
            {
                let (name, ty) = self.owned.remove(i);
                let code = self.drop_code(ty, &name, &format!("{name}_n"));
                self.line(&code);
            }
        }
        Ok(Some(self.eager(Ty::Dyn, &format!("super_take({at})"))))
    }

    /// The list at `at` is about to change where it is: a copy of it if something else holds it.
    fn own_list(&mut self, ty: Ty, at: &str, len: &str) {
        let room = self.fresh("c");
        self.declare(&room, "int64_t ", "0");
        self.note_count();
        self.writes_mem = true;
        self.elems_change();
        self.line(&format!(
            "{at} = ({})sup_own({at}, {len}, &{room}, sizeof({}), {});",
            ty.cty().trim_end(),
            ty.c_elem(),
            self.parts(ty)
        ));
    }

    /// The variable `root` of slot `s` gets a hold of its own before a part of it is changed.
    /// Returns whether it has one.
    fn own_slot(&mut self, s: u16, root: &str) -> bool {
        if self.st.held.contains_key(root) {
            return true;
        }
        // An argument that the caller keeps: the body starts with a hold once this is known.
        self.note_param_write(s);
        self.param_own.contains(&s)
    }

    /// The variable of a place and a C expression for the address of the general value there.
    /// Every container on the way gets a single holder when that is worked out.
    fn address(&mut self, place: &Place) -> Res<Option<(String, String)>> {
        let mut steps = place.steps.iter();
        let (root, mut at) = match place.root {
            Root::Global(g) => {
                let global = self.plan.globals.get(&g.index());
                if global.is_none_or(|global| global.ty != Ty::Dyn) {
                    return Ok(None);
                }
                let name = format!("super_globals[{}]", g.index());
                (name.clone(), name)
            }
            Root::Slot(s) => {
                let mut ty = self.st.locals[s as usize];
                let (root, mut len) = names(&format!("l{s}"), ty);
                // The list of an `@` parameter is the caller's, which has the only hold.
                let lent = ty.is_arr()
                    && self.is_mut_param_slot(s as usize)
                    && !self.is_replaced(s as usize);
                if self.st.lelem[s as usize].is_some()
                    || self.owned.iter().any(|(name, _)| *name == root)
                    || !(lent || self.own_slot(s, &root))
                {
                    return Ok(None);
                }
                let mut at = root.clone();
                while ty != Ty::Dyn {
                    match (ty, steps.next()) {
                        (Ty::Struct(id), Some(Step::Field(field))) => {
                            let def = self.struct_def(id);
                            let Some(field) = def.field(self.interner.resolve(*field)) else {
                                return Ok(None);
                            };
                            len = format!("{at}.{}", len_member(&field.member));
                            at = format!("{at}.{}", field.member);
                            ty = field.ty;
                        }
                        (Ty::ArrStruct(id), Some(step)) => {
                            let index = match step {
                                Step::Field(_) => return Ok(None),
                                Step::Const(c) => self.const_v(self.pc, *c)?,
                                Step::Slot(s) => self.load_local(*s)?,
                            };
                            if !matches!(index.ty, Ty::I64 | Ty::Dyn) {
                                return Ok(None);
                            }
                            if !(lent && at == root) {
                                self.own_list(ty, &at, &len);
                            }
                            let index = format!("sup_ix({}, {len})", self.idx_expr(&index)?);
                            at = format!("{at}[{}]", self.eager(Ty::I64, &index).a);
                            ty = Ty::Struct(id);
                        }
                        _ => return Ok(None),
                    }
                }
                (root, at)
            }
        };
        at.insert(0, '&');
        for step in steps {
            let index = match step {
                Step::Field(field) => {
                    let name = escape(self.interner.resolve(*field));
                    at = format!("super_field_place({at}, \"{name}\")");
                    continue;
                }
                Step::Const(c) => self.const_v(self.pc, *c)?,
                Step::Slot(s) => self.load_local(*s)?,
            };
            if !matches!(index.ty, Ty::I64 | Ty::Str | Ty::Dyn) {
                return Ok(None);
            }
            at = format!("super_index_place({at}, {})", self.box_lent(&index)?);
        }
        Ok(Some((root, at)))
    }

    /// `n` pairs of a name and a value become a general value.
    fn make_general(&mut self, pc: usize, n: usize, what: General) -> Res<()> {
        let items = self.pop_args(2 * n)?;
        if items.iter().any(|v| v.ty == Ty::Bot) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if let General::Sum(name, _, tag) = what
            && self.chunk.drops.kind(name, Some(tag)).is_some()
        {
            return self.err("a value with a `drop` method");
        }
        self.note_impure();
        let parts = self.parts_array(&items)?;
        let birth =
            |kind: u8, label: &str| super::boxed::birth(self.chunk, pc, n as u32, kind, label);
        let e = match what {
            General::Map => format!("super_obj_lit({}, {parts}, {n})", birth(1, "NULL")),
            General::Record => format!("super_obj_lit({}, {parts}, {n})", birth(0, "NULL")),
            General::Sum(name, case, tag) => {
                let label = format!("\"{}\"", escape(self.interner.resolve(name)));
                let case = escape(self.interner.resolve(case));
                if n == 0 {
                    super::boxed::empty_case(tag, &label, &case)
                } else {
                    format!(
                        "super_sum_lit({}, {tag}, \"{case}\", {parts}, {n})",
                        birth(2, &label)
                    )
                }
            }
        };
        let v = self.eager(Ty::Dyn, &e);
        self.push(v);
        Ok(())
    }

    /// Store `val` in field `f` of the struct at `place`, releasing what was there.
    fn put_field(&mut self, place: &str, f: &SField, val: &V) -> Res<()> {
        let stores = self.field_stores(f, val)?;
        let mut stores = stores.iter().map(|(m, e)| (format!("{place}.{m}"), e));
        let Some((lhs, new)) = stores.next() else {
            return Ok(());
        };
        let len = stores.next();
        let owns = self.owns(f.ty);
        if owns {
            self.note_count();
        }
        let len = len.as_ref().map(|(lhs, n)| (lhs.as_str(), n.as_str()));
        let code = self.put_code(&lhs, f.ty, new, len, owns);
        self.line(&code);
        Ok(())
    }

    /// `GetField` at `pc` reads a field of a local of ours that is replaced before it is read
    /// again.
    fn takes_field(&self, pc: usize, base: &V) -> bool {
        // Elements change where they are.
        if self.sets_element_of(pc) {
            return false;
        }
        let mut before = self.chunk.ops[..pc].iter().rev();
        let Some(Op::LoadLocal(s)) = before.find(|op| !matches!(op, Op::GetField(_))) else {
            return false;
        };
        let root = base.a.split('.').next().unwrap_or("");
        root == names(&format!("l{s}"), self.st.locals[*s as usize]).0
            && self.plan.analysis.takes_field(pc)
            && self.st.held.contains_key(root)
            && !self.vs.iter().any(|v| self.reads_slot(v, *s))
            && !self.st.lelem.iter().enumerate().any(|(slot, elem)| {
                let read = |e: &ElemRef| self.touches(&e.a, root);
                elem.as_ref().is_some_and(read)
                    && slot_live_after(self.chunk, pc, slot as u16, self.end, self.nslots)
            })
    }

    /// Is the list of flat values that `pc` reads only there to store one of its elements?
    fn sets_element_of(&self, pc: usize) -> bool {
        let mut above = 0;
        for op in self.chunk.ops[pc + 1..].iter().take(16) {
            match op {
                Op::LoadLocal(_) | Op::LoadConst(_) => above += 1,
                Op::IndexSet | Op::StoreSliceUnchecked => return above == 2,
                _ => return false,
            }
        }
        false
    }

    fn index_get(&mut self, pc: usize, unchecked: bool) -> Res<()> {
        let mut idx = self.pop()?;
        let mut base = self.pop()?;
        if self.is_table(&base) {
            base = V::bot();
        } else if matches!(base.ty, Ty::Struct(_) | Ty::Unit) || base.ty.is_scalar() {
            base = self.general(&base)?;
        } else if matches!(idx.ty, Ty::Str | Ty::Unit | Ty::Struct(_)) && base.ty.is_arr() {
            // General code says what is wrong with it.
            idx = self.general(&idx)?;
        }
        if base.ty == Ty::Bot || idx.ty == Ty::Bot {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if base.ty == Ty::ArrEmpty {
            // A field / literal (no local deps) that is still `[]` once the fixpoint settled is
            // empty on every run, so the read is always out of range.
            if self.plan.empty_reads_zero && base.deps.is_empty() {
                let i = self.idx_expr(&idx)?;
                self.line(&format!("sup_oob({i}, 0);"));
                self.push(V::unit());
                return Ok(());
            }
            // Element class not fixed yet (a later pass resolves it); never resolved ⇒ boxed.
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if base.ty == Ty::Dyn {
            let at = self.box_lent(&idx)?;
            let mut v = self.eager(Ty::Dyn, &format!("super_index_get({}, {at})", base.a));
            v.arr_field = PART_OF.into();
            v.place = part_of(&base, idx.step);
            self.push(v);
            return Ok(());
        }
        let i = self.idx_expr(&idx)?;
        if base.ty == Ty::Str {
            let e = format!("sup_str_at({}, {i})", base.a);
            let v = self.eager(Ty::Str, &e);
            self.push(v);
            return Ok(());
        }
        let Some(elem) = base.ty.elem() else {
            return self.err(format!("indexing a {:?}", base.ty));
        };
        self.note_load(base.root, lin_of(&idx));
        if let Some(num) = base.ty.narrow() {
            let at = if unchecked {
                i
            } else {
                format!("sup_ix({i}, {})", base.b)
            };
            let wide = computed(num);
            let e = format!("({}){}[{at}]", wide.cty().trim_end(), base.a);
            let v = self.eager(wide, &e);
            self.push(v);
            return Ok(());
        }
        let copied = |marks: &Marks| marks.share.contains(&pc) || marks.detach.contains(&pc);
        if base.ty.is_nested_arr()
            && base.ty != Ty::ArrEmpties
            && self.sets_element_of(pc)
            && !self.marks.is_some_and(copied)
        {
            // `grid[y][x] = v` changes the row where it is, unless something else holds it.
            let at = if unchecked {
                i
            } else {
                format!("sup_ix({i}, {})", base.b)
            };
            let k = self.eager(Ty::I64, &at).a;
            self.elems_change();
            self.note_store(base.root, None);
            self.note_count();
            let row = format!("{}[{k}]", base.a);
            let (list, room) = (format!("{row}.p"), self.fresh("c"));
            self.declare(&room, "int64_t ", "0");
            self.line(&format!(
                "{list} = ({})sup_own({list}, {row}.n, &{room}, sizeof({}), nullptr);",
                elem.cty().trim_end(),
                elem.c_elem()
            ));
            let mut v = V::arr(elem, list.clone(), format!("{row}.n"), UNKNOWN_ROOT);
            v.deps = merge_deps(&base.deps, &[ELEM_DEP]);
            v.arr_field = list;
            self.push(v);
            return Ok(());
        }
        if base.ty == Ty::ArrEmpties {
            self.line(&format!("(void)sup_ix({i}, {});", base.b));
            self.push(V::empty_arr());
            return Ok(());
        }
        if base.ty.is_nested_arr() {
            // Element arrays are (pointer, length) pairs stored inline.
            let ld = match base.ty {
                Ty::ArrAF => "sup_ld_aaf".to_string(),
                Ty::ArrRows(num) => format!("{}_ld", rows_name(num)),
                _ => "sup_ld_aa".to_string(),
            };
            let e = if unchecked {
                format!("{}[{i}]", base.a)
            } else {
                format!("{ld}({}, {}, {i})", base.a, base.b)
            };
            let tmp = self.fresh("e");
            self.declare(&tmp, &format!("{} ", base.ty.c_elem()), "{nullptr, 0}");
            self.assign(&tmp, &e);
            let v = self.lend_row(elem, &tmp, &[&base]);
            self.push(v);
            return Ok(());
        }
        if elem.is_struct() {
            // Keep `p[i]` as a C lvalue so `p[i].f = v` stores in place (peer `|*b|`).
            // The index is checked once, here, so every later use of the lvalue is in range.
            let k = if unchecked {
                self.eager(Ty::I64, &i).a
            } else {
                self.eager(Ty::I64, &format!("sup_ix({i}, {})", base.b)).a
            };
            let mut v = V::new(elem, format!("{}[{k}]", base.a));
            v.root = base.root;
            v.deps = merge_deps(&base.deps, &[ELEM_DEP]);
            v.elem_lv = true;
            v.place = part_of(&base, idx.step);
            self.push(v);
            return Ok(());
        }
        if elem == Ty::Str {
            let e = if unchecked {
                format!("{}[{i}]", base.a)
            } else {
                format!("sup_ld_s({}, {}, {i})", base.a, base.b)
            };
            let v = self.lend(elem, &e, &[&base]);
            self.push(v);
            return Ok(());
        }
        let e = if unchecked {
            format!("{}[{i}]", base.a)
        } else {
            format!("{}[sup_ix({i}, {})]", base.a, base.b)
        };
        let v = self.eager(elem, &e);
        self.push(v);
        Ok(())
    }

    fn idx_expr(&self, idx: &V) -> Res<String> {
        match idx.ty {
            Ty::I64 => Ok(idx.a.clone()),
            Ty::Dyn => Ok(format!("super_index_i({})", idx.a)),
            // Everything else stops the program, with the message of the boxed code.
            t => self.err(format!("index of class {t:?}")),
        }
    }

    /// `e`, which is `v` in the class that is computed with, for a place of this width. A
    /// constant that fits needs no test.
    fn as_stored(&self, num: Num, v: &V, e: String) -> Res<String> {
        match v.cst {
            Some(Cst::I(n)) if num.has(n) => Ok(e),
            // Nothing says that this list is one of such numbers, so any other may come.
            _ if self.open_store => self.err("a number of any size for a list of fewer bits"),
            _ => Ok(stored(num, &e)),
        }
    }

    fn store_elem_expr(&mut self, arr: Ty, val: &V) -> Res<String> {
        let elem = arr.elem().ok_or("store into non-array")?;
        match (elem, val.ty) {
            (Ty::Str, Ty::Str) => Ok(self.take(val)),
            (Ty::F64, Ty::F64 | Ty::I64) | (Ty::I64, Ty::I64) | (Ty::Bool, Ty::Bool) => {
                let e = self.conv(val, elem)?;
                match arr.narrow() {
                    Some(num) => self.as_stored(num, val, e),
                    None => Ok(e),
                }
            }
            (Ty::Struct(a), Ty::Struct(b)) if a == b => Ok(self.take(val)),
            (elem, val) => self.err(format!("{val:?} stored into an array of {elem:?}")),
        }
    }

    /// Bounds-checked (or BCE-proven `unchecked`) store of `e` into `base[i]`. The array takes
    /// `e` over and releases what was there.
    fn emit_elem_store(&mut self, base: &V, i: &str, e: &str, unchecked: bool) {
        let at = if unchecked {
            i.to_string()
        } else {
            format!("sup_ix({i}, {})", base.b)
        };
        match base.ty.elem() {
            Some(elem) if self.owns(elem) => {
                self.note_count();
                let k = self.eager(Ty::I64, &at).a;
                let code = self.put_code(&format!("{}[{k}]", base.a), elem, e, None, true);
                self.line(&code);
            }
            _ => self.line(&format!("{}[{at}] = {e};", base.a)),
        }
    }

    fn index_set(&mut self, unchecked: bool) -> Res<()> {
        let val = self.pop()?;
        let idx = self.pop()?;
        let mut base = self.pop()?;
        if matches!(base.ty, Ty::Struct(_) | Ty::Unit | Ty::Str) || base.ty.is_scalar() {
            base = self.general(&base)?;
        }
        if base.ty == Ty::Bot || idx.ty == Ty::Bot || val.ty == Ty::Bot {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if base.ty == Ty::ArrEmpty {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if base.ty == Ty::Dyn {
            let to = self.changed(&base, &[&idx, &val])?;
            let (at, new) = (self.box_lent(&idx)?, self.part(&val)?);
            let v = self.eager(Ty::Dyn, &format!("super_index_set({to}, {at}, {new})"));
            self.push(v);
            return Ok(());
        }
        if !base.ty.is_iter_arr() {
            return self.err(format!("indexed store into {:?}", base.ty));
        }
        if val.ty != Ty::Top && !base.ty.stores(val.ty) {
            // From here on it is a list of anything.
            let to = self.part(&base)?;
            let (at, new) = (self.box_lent(&idx)?, self.part(&val)?);
            let v = self.eager(Ty::Dyn, &format!("super_index_set({to}, {at}, {new})"));
            self.push(v);
            return Ok(());
        }
        let i = self.idx_expr(&idx)?;
        let owns = base.ty.elem().is_some_and(|e| self.owns(e));
        if owns || matches!(base.ty, Ty::ArrStruct(_)) {
            self.elems_change();
        }
        // An element that was changed in place (`p[i].f = …`, `@p[i]`) is already there.
        let same_array = val.a.strip_prefix(&format!("{}[", base.a));
        if val.elem_lv
            && let Some(k) = same_array.and_then(|k| k.strip_suffix(']'))
        {
            let at = if unchecked {
                self.eager(Ty::I64, &i).a
            } else {
                self.eager(Ty::I64, &format!("sup_ix({i}, {})", base.b)).a
            };
            let e = self.store_elem_expr(base.ty, &val)?;
            let code = self.put_code(&format!("{}[{at}]", base.a), val.ty, &e, None, true);
            self.line(&format!("if ({at} != {k}) {code}"));
            self.push(base);
            return Ok(());
        }
        if base.ty.is_nested_arr() {
            let rows = Ty::grow_of(val.ty).unwrap_or(base.ty);
            let base = self.with_rows(base, rows);
            let val = self.as_row(val, base.ty);
            if base.ty.elem() != Some(val.ty) {
                return self.err(format!("{:?} stored into {:?}", val.ty, base.ty));
            }
            let at = if unchecked {
                i.clone()
            } else {
                format!("sup_ix({i}, {})", base.b)
            };
            let k = self.eager(Ty::I64, &at).a;
            let row = format!("{}[{k}]", base.a);
            self.note_count();
            self.note_store(base.root, lin_of(&idx));
            let own = val.arr_field.strip_prefix(&format!("{}[", base.a));
            if let Some(from) = own.and_then(|own| own.strip_suffix("].p")) {
                // The row was changed where it is.
                let (held, old) = (self.hold_expr(val.ty, &val.a), self.fresh("e"));
                let pair = base.ty.c_elem();
                self.line(&format!(
                    "if ({k} != {from}) {{ {pair} {old} = {row}; {row} = ({pair}){{{held}, {}}}; \
                     sup_drop({old}.p); }}",
                    val.b
                ));
            } else {
                self.put_row(base.ty, &row, &val);
            }
            self.push(base);
            return Ok(());
        }
        let e = self.store_elem_expr(base.ty, &val)?;
        self.note_store(base.root, lin_of(&idx));
        self.emit_elem_store(&base, &i, &e, unchecked);
        self.push(base);
        Ok(())
    }

    // ----- value structs ----------------------------------------------------------------

    /// Text of a `LoadConst` string key (struct literals push `"field", value` pairs).
    fn const_str(&self, v: &V) -> Option<String> {
        let c: usize = match v.sconst {
            Some(c) => c as usize,
            None => v.a.strip_prefix("SUPER_STR_")?.parse().ok()?,
        };
        match self.chunk.consts.get(c) {
            Some(Value::Str(s)) if v.ty == Ty::Str => Some(s.to_string()),
            _ => None,
        }
    }

    /// `(member, C expression)` stores that put `v` into field `f`, which takes `v` over. The
    /// second one of an array is its length.
    fn field_stores(&mut self, f: &SField, v: &V) -> Res<Vec<(String, String)>> {
        let v = &self.with_rows(v.clone(), f.ty);
        Ok(match f.ty {
            Ty::Dyn => vec![(f.member.clone(), self.part(v)?)],
            t if t.is_scalar() => {
                let mut e = self.conv(v, t)?;
                if let Some(num) = f.num.filter(|num| t == computed(*num)) {
                    e = self.as_stored(num, v, e)?;
                }
                vec![(f.member.clone(), e)]
            }
            Ty::ArrEmpty if v.ty == Ty::ArrEmpty => vec![],
            Ty::Unit if v.ty == Ty::Unit => vec![],
            Ty::Opt(part) if v.ty == Ty::Unit || v.ty == part.ty() => {
                let cty = f.ty.cty();
                let made = match v.ty {
                    Ty::Unit => f.ty.zero_expr().into_owned(),
                    _ => format!("({}){{true, {}}}", cty.trim_end(), self.take(v)),
                };
                vec![(f.member.clone(), made)]
            }
            t if t.is_arr() && v.ty == Ty::ArrEmpty => vec![
                (f.member.clone(), "nullptr".into()),
                (len_member(&f.member), "0".into()),
            ],
            t if v.ty != t => {
                return self.err(format!(
                    "struct field `{}` expects {t:?}, got {:?}",
                    f.name, v.ty
                ));
            }
            t if t.is_arr() => vec![
                (f.member.clone(), self.take(v)),
                (len_member(&f.member), v.b.clone()),
            ],
            _ => vec![(f.member.clone(), self.take(v))],
        })
    }

    fn struct_def(&self, id: u32) -> Rc<SDef> {
        self.plan.structs[id as usize].clone()
    }

    /// `MakeStruct(name, n)`: `n` (key, value) pairs → a typed C compound literal.
    fn make_struct(&mut self, pc: usize, name: Option<super_core::SymId>, n: usize) -> Res<()> {
        if name.is_none() && n == 0 {
            // `{}`, a map that is filled later.
            return self.make_general(pc, 0, General::Record);
        }
        let items = self.pop_args_or_none(2 * n)?;
        let mut fields: Vec<(String, V)> = Vec::with_capacity(n);
        for pair in items.as_chunks::<2>().0 {
            let key = self
                .const_str(&pair[0])
                .ok_or("struct field key is not a constant string")?;
            // The VM inserts pairs last-to-first, so the earliest duplicate wins.
            if !fields.iter().any(|(k, _)| *k == key) {
                fields.push((key, pair[1].clone()));
            }
        }
        if fields.iter().any(|(_, v)| v.ty == Ty::Bot) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        let label = name.map(|s| self.interner.resolve(s).to_string());
        for (field, value) in &mut fields {
            *value = self.as_declared(label.as_deref(), field, value.clone())?;
        }
        let shape: Vec<(String, Ty)> = fields.iter().map(|(k, v)| (k.clone(), v.ty)).collect();
        let id = self.plan.intern_struct(label, &shape)?;
        let def = self.struct_def(id);
        let mut inits = Vec::with_capacity(def.fields.len());
        for f in &def.fields {
            let v = fields
                .iter()
                .find(|(k, _)| *k == f.name)
                .map(|(_, v)| v)
                .ok_or("struct literal lost a field")?;
            for (m, e) in self.field_stores(f, v)? {
                inits.push(format!(".{m} = {e}"));
            }
        }
        let ty = Ty::Struct(id);
        let lit = format!("({}){{{}}}", struct_c_name(id), inits.join(", "));
        let v = self.eager(ty, &lit);
        self.push(v);
        Ok(())
    }

    /// A function value is a struct of what the function captures. Each function has a class of
    /// its own, so a call of the value is a call of that function.
    fn make_fn(&mut self, fi: usize, captures: usize) -> Res<()> {
        let values = self.pop_args_or_none(captures)?;
        if values.iter().any(|v| v.ty == Ty::Bot) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        let depth = values.iter().map(|v| self.plan.function_depth(v.ty)).max();
        if depth.unwrap_or(0) >= MAX_FUNCTION_DEPTH {
            return self.err("function values inside each other");
        }
        let shape: Vec<(String, Ty)> = values
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("c{i}"), v.ty))
            .collect();
        if let Some((_, ty)) = shape.iter().find(|(_, ty)| !ty.is_field()) {
            return self.err(format!("a function value captures {ty:?}"));
        }
        // The classes belong to the name: no type says what a capture is, so none may widen.
        let classes: Vec<String> = shape.iter().map(|(_, ty)| format!("{ty:?}")).collect();
        let label = format!("|{fi}|{}", classes.join(","));
        let id = self.plan.intern_struct(Some(label), &shape)?;
        Rc::make_mut(&mut self.plan.structs[id as usize]).function = Some(fi);
        let def = self.struct_def(id);
        let mut inits = Vec::with_capacity(values.len());
        for (f, v) in def.fields.iter().zip(&values) {
            for (m, e) in self.field_stores(f, v)? {
                inits.push(format!(".{m} = {e}"));
            }
        }
        let lit = format!("({}){{{}}}", struct_c_name(id), inits.join(", "));
        let v = self.eager(Ty::Struct(id), &lit);
        self.push(v);
        Ok(())
    }

    /// Calls a function value with the `n` arguments above it.
    fn call_value(&mut self, pc: usize, n: usize) -> Res<()> {
        let args = self.pop_args(n)?;
        let value = self.pop()?;
        let id = match value.ty {
            Ty::Bot => {
                self.saw_bot = true;
                self.push(V::bot());
                return Ok(());
            }
            Ty::Struct(id) => Some(id),
            _ => None,
        };
        let def = id.map(|id| self.struct_def(id));
        let Some((def, fi)) = def.and_then(|def| Some((def.clone(), def.function?))) else {
            return self.call_general(pc, &value, &args);
        };
        let called = &self.chunk.functions[fi];
        let all = def.fields.len() + n;
        if called.arity as usize != all || called.mut_params.contains(&true) {
            return self.err("call of a function value with other arguments");
        }
        for (i, f) in def.fields.iter().enumerate() {
            let mut v = self.field_of(&value, f);
            // The function value keeps what it has captured.
            let takes = self.plan.owners.is_none_or(|o| o.takes(fi, i as u16));
            if takes && let Some(copy) = self.own_copy(pc, &v, true)? {
                v = copy;
            }
            self.push(v);
        }
        for v in args {
            self.push(v);
        }
        self.call(pc, fi, all, None)
    }

    /// Call the general value `value`, which is a function if the program is right.
    fn call_general(&mut self, pc: usize, value: &V, args: &[V]) -> Res<()> {
        if args.iter().any(|a| a.ty == Ty::Bot) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        let f = self.general(value)?;
        self.note_impure();
        self.note_count();
        self.elems_change();
        let parts = self.parts_array(args)?;
        self.drop_dead(pc);
        let call = format!("super_call_value({}, {parts}, {})", f.a, args.len());
        let v = self.eager(Ty::Dyn, &call);
        self.push(v);
        Ok(())
    }

    /// The field `f` of `base`, where it is.
    fn field_of(&self, base: &V, f: &SField) -> V {
        if f.ty == Ty::ArrEmpty {
            return V::empty_arr();
        }
        if f.ty == Ty::Unit {
            return V::unit();
        }
        let path = format!("{}.{}", base.a, f.member);
        let mut v = if f.ty.is_arr() {
            let len = format!("{}.{}", base.a, len_member(&f.member));
            let mut v = V::arr(f.ty, path.clone(), len, UNKNOWN_ROOT);
            // Remember the field place so `w.bodies = bodies_tmp` after in-place
            // `@w.bodies[i]` CallMut can be recognized as a no-op write-back.
            v.arr_field = path;
            v
        } else if f.num.is_some_and(|num| f.ty == computed(num)) {
            // C would compute with 32 bits.
            V::new(f.ty, format!("(({}){path})", f.ty.cty().trim_end()))
        } else {
            V::new(f.ty, path)
        };
        v.deps.clone_from(&base.deps);
        v
    }

    /// Whether the code after `pc` goes from a value of class `ty` into a general value: only
    /// that part is then taken out, from where it is.
    fn goes_deeper(&self, pc: usize, mut ty: Ty) -> bool {
        let mut at = pc + 1;
        loop {
            let indexes = matches!(
                self.chunk.ops.get(at..at + 2),
                Some([Op::LoadLocal(_) | Op::LoadConst(_), Op::IndexGet])
            );
            match (ty, self.chunk.ops.get(at)) {
                (Ty::Dyn, op) => return indexes || matches!(op, Some(Op::GetField(_))),
                (Ty::ArrStruct(id), _) if indexes => {
                    ty = Ty::Struct(id);
                    at += 1;
                }
                (Ty::Struct(id), Some(Op::GetField(field))) => {
                    let def = &self.plan.structs[id as usize];
                    match def.field(self.interner.resolve(*field)) {
                        Some(f) => ty = f.ty,
                        None => return false,
                    }
                }
                _ => return false,
            }
            at += 1;
        }
    }

    fn get_field(&mut self, pc: usize, field: super_core::SymId) -> Res<()> {
        let mut base = self.pop()?;
        let wrong = base.ty.is_arr() || base.ty.is_scalar();
        if wrong || matches!(base.ty, Ty::Unit | Ty::Str | Ty::ArrEmpty) {
            base = self.general(&base)?;
        }
        let fname = self.interner.resolve(field);
        let id = match base.ty {
            Ty::Bot => {
                self.saw_bot = true;
                self.push(V::bot());
                return Ok(());
            }
            Ty::Struct(id) => id,
            Ty::Dyn
                if self.takes_field(pc, &base)
                    && self.is_variable(&base)
                    && !self.goes_deeper(pc, Ty::Dyn) =>
            {
                // The field is about to be replaced.
                self.note_write_var(&base.a);
                let e = format!(
                    "super_take(super_field_place(&{}, \"{}\"))",
                    base.a,
                    escape(fname)
                );
                let v = self.eager(Ty::Dyn, &e);
                self.push(v);
                return Ok(());
            }
            Ty::Dyn => {
                let e = format!("super_obj_get({}, \"{}\")", base.a, escape(fname));
                let mut v = self.lend(Ty::Dyn, &e, &[&base]);
                v.place = part_of(&base, Some(Step::Field(field)));
                self.push(v);
                return Ok(());
            }
            t => return self.err(format!("GetField .{fname} on {t:?}")),
        };
        let def = self.struct_def(id);
        let Some(f) = def.field(fname) else {
            // VM: a missing field reads as `null`.
            self.push(V::unit());
            return Ok(());
        };
        if f.ty == Ty::ArrEmpty {
            self.push(V::empty_arr());
            return Ok(());
        }
        if f.ty == Ty::Unit {
            // Something may be stored there in code that comes later.
            self.saw_bot |= !self.plan.empty_reads_zero;
            self.push(match self.plan.empty_reads_zero {
                true => V::unit(),
                false => V::bot(),
            });
            return Ok(());
        }
        let path = format!("{}.{}", base.a, f.member);
        let deeper = self.goes_deeper(pc, f.ty);
        if f.ty.is_arr() && !deeper && self.takes_field(pc, &base) {
            // The field is about to be replaced: its array moves out and can grow in place.
            let len = format!("{}.{}", base.a, len_member(&f.member));
            let mut v = self.eager_arr(f.ty, &path, &len, UNKNOWN_ROOT);
            self.note_write_var(base.a.split('.').next().unwrap_or(""));
            self.line(&format!("{path} = nullptr; {len} = 0;"));
            self.forget_field(&path);
            let c = cap_name(&v.a);
            self.declare(&c, "int64_t ", "0");
            let spare = format!("sup_spare({}, {}, sizeof({}))", v.a, v.b, f.ty.c_elem());
            self.assign(&c, &spare);
            v.c = c;
            self.push(v);
            return Ok(());
        }
        if matches!(f.ty, Ty::Str | Ty::Dyn)
            && self.owns(f.ty)
            && !deeper
            && self.takes_field(pc, &base)
        {
            // The same for a text or a general value.
            let v = self.eager(f.ty, &path);
            self.note_write_var(base.a.split('.').next().unwrap_or(""));
            self.line(&format!("{path} = {};", f.ty.zero()));
            self.push(v);
            return Ok(());
        }
        if matches!(f.ty, Ty::Struct(_) | Ty::Opt(_))
            && self.owns(f.ty)
            && !deeper
            && self.takes_field(pc, &base)
        {
            let v = self.eager(f.ty, &path);
            self.note_write_var(base.a.split('.').next().unwrap_or(""));
            self.line(&format!("{path} = {};", f.ty.zero_expr()));
            self.forget_field(&format!("{path}."));
            self.push(v);
            return Ok(());
        }
        let mut v = self.field_of(&base, f);
        v.place = part_of(&base, Some(Step::Field(field)));
        self.push(v);
        Ok(())
    }

    /// The value for a field as the declaration of the field says. A general value is taken out if
    /// a number, a `bool` or a text is declared, so that it does not make the field general, and
    /// `[]` is a list of what is declared.
    fn as_declared(&mut self, label: Option<&str>, field: &str, value: V) -> Res<V> {
        let known = label.and_then(|label| self.plan.declared.get(&(label, field)).copied());
        let Some((_, known)) = known else {
            return Ok(value);
        };
        match (value.ty, known.held, Ty::from_tag(known.class)) {
            (Ty::Dyn | Ty::Opt(_), Some(held), _) => {
                let value = self.whole(value)?;
                self.push(value);
                self.hold(held, false)?;
                self.pop()
            }
            (Ty::ArrEmpty, _, Some(list)) if list.is_arr() => {
                Ok(self.eager_arr(list, "nullptr", "0", UNKNOWN_ROOT))
            }
            _ => Ok(value),
        }
    }

    /// `SetField`: value semantics, so the update lands on a copy unless the result is
    /// stored straight back into the local the base was loaded from (`s.x = …` / `s.x += …`).
    fn set_field(&mut self, pc: usize, field: super_core::SymId) -> Res<()> {
        let val = self.pop_or_none()?;
        let base = self.pop()?;
        let base = absent_as_general(base);
        let fname = self.interner.resolve(field).to_string();
        if base.ty == Ty::Bot || val.ty == Ty::Bot {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if base.ty == Ty::Dyn {
            let (to, new) = (self.changed(&base, &[&val])?, self.part(&val)?);
            let e = format!(
                "super_obj_with({to}, {}, {new})",
                super::boxed::literal(&fname)
            );
            let v = self.eager(Ty::Dyn, &e);
            self.push(v);
            return Ok(());
        }
        let Ty::Struct(id) = base.ty else {
            return self.err(format!("SetField .{fname} on {:?}", base.ty));
        };
        let label = self.struct_def(id).label.clone();
        let val = self.as_declared(label.as_deref(), &fname, val)?;
        if self.struct_def(id).field(&fname).is_none() {
            return self.err(format!("SetField adds field `{fname}` to a value struct"));
        }
        if self.plan.widen_field(id, &fname, val.ty)? {
            // Re-lowered next round with the wider field class.
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        let def = self.struct_def(id);
        let f = def.field(&fname).ok_or("struct field vanished")?;
        // Writing the field's own array back after an element store (`@p.f[i] = x`) keeps it.
        let fmember = f.member.clone();
        let field_ptr = format!("{}.{fmember}", base.a);
        let same_arr = f.ty.is_arr()
            && val.from_call.is_none()
            && (val.a == field_ptr || val.arr_field == field_ptr);
        // Array-element lvalue: `bodies[i].vx = …` stores through `bodies[i]` (no struct copy).
        if base.elem_lv {
            self.elems_change();
            self.note_store(base.root, None);
            self.note_write_var(&base.a);
            if !same_arr {
                self.put_field(&base.a, f, &val)?;
                self.forget_field(&field_ptr);
            }
            self.push(base);
            return Ok(());
        }
        let in_place = base.rmw.filter(|&s| {
            base.deps == [s]
                && base.a == names(&format!("l{s}"), base.ty).0
                && match self.chunk.ops.get(pc + 1) {
                    Some(Op::StoreLocal(d)) => *d == s,
                    Some(Op::Dup) => {
                        matches!(self.chunk.ops.get(pc + 2), Some(Op::StoreLocal(d)) if *d == s)
                    }
                    _ => false,
                }
        });
        let out = match in_place {
            Some(s) => {
                self.materialize_dep(s);
                self.note_param_write(s);
                self.note_slot_write(s, false);
                let mut v = V::new(base.ty, base.a.clone());
                v.deps = vec![s];
                v.rmw = Some(s);
                if self.owns(base.ty) {
                    self.st.held.insert(base.a.as_str(), base.ty);
                }
                v
            }
            None => {
                let new = self.take(&base);
                self.eager(base.ty, &new)
            }
        };
        self.note_write_var(&out.a);
        // Skip no-op `s.arr = s.arr` after in-place element stores (same pointer expr).
        if !same_arr {
            self.put_field(&out.a, f, &val)?;
            self.forget_field(&format!("{}.{fmember}", out.a));
        }
        self.push(out);
        Ok(())
    }

    // ----- loops ------------------------------------------------------------------------

    /// `v`, and the empty list when it is a `[]` that no variable holds and that got no element
    /// anywhere.
    fn settled_empty(&mut self, v: V) -> Res<V> {
        let general = self.plan.insts[self.inst].general_lists;
        if v.ty != Ty::ArrEmpty || !self.plan.empty_reads_zero || !(v.deps.is_empty() || general) {
            return Ok(v);
        }
        let list = self.part(&v)?;
        Ok(self.eager(Ty::Dyn, &list))
    }

    fn iter_begin(&mut self, pc: usize) -> Res<()> {
        let Some(t) = iter_next_after(self.chunk, pc) else {
            return self.err("IterBegin without IterNext");
        };
        // An earlier pass may have seen a list of another kind here.
        self.iter_slot.remove(&t);
        let it = self.pop()?;
        let mut it = self.settled_empty(it)?;
        if self.is_table(&it) {
            it = V::bot();
        } else if matches!(it.ty, Ty::Struct(_) | Ty::Unit) || it.ty.is_scalar() {
            it = self.general(&it)?;
        }
        if it.ty == Ty::ArrEmpty || it.ty == Ty::Bot {
            // Element class not fixed yet (an empty literal, or a callee whose result is still
            // unresolved): a zero-trip array walk whose `it` is unresolved, so element-typed
            // uses (`it.field`) wait for the widening pass instead of failing on a stand-in.
            self.saw_bot = true;
            let n = format!("it{t}_n");
            self.declare(&n, "int64_t ", "0");
            self.assign(&n, "0");
            self.has_loops = true;
            self.iter_root.insert(t, 0);
            self.st.iters.push(IterTy {
                head: t,
                kind: IterKind::Arr(Ty::ArrEmpty),
            });
            return Ok(());
        }
        self.has_loops = true;
        match it.ty {
            Ty::Range => {
                let lo = format!("it{t}_lo");
                let hi = format!("it{t}_hi");
                self.declare(&lo, "int64_t ", "0");
                self.declare(&hi, "int64_t ", "0");
                let (a, b) = (it.a.clone(), it.b.clone());
                self.assign(&lo, &a);
                self.assign(&hi, &b);
                let lo_cst = match it.cst {
                    Some(Cst::I(k)) => Some(k),
                    _ => None,
                };
                let hi_cst = match &it.lin {
                    Some(l) if l.terms.is_empty() => Some(l.off),
                    _ => None,
                };
                self.st.iters.push(IterTy {
                    head: t,
                    kind: IterKind::Range { lo_cst, hi_cst },
                });
            }
            ty if ty.is_iter_arr() => {
                let p = format!("it{t}_a");
                let n = format!("it{t}_n");
                self.declare(&p, &ty.cty(), "nullptr");
                self.declare(&n, "int64_t ", "0");
                // The loop holds the array: the body may replace the variable it came from.
                let own = self.take(&it);
                self.note_count();
                self.assign(&p, &own);
                self.assign(&n, &it.b);
                self.iter_root.insert(t, it.root);
                if let Some(Op::LoadLocal(s)) = pc.checked_sub(1).map(|p| &self.chunk.ops[p])
                    && it.a == names(&format!("l{s}"), ty).0
                {
                    self.iter_slot.insert(t, *s);
                }
                self.st.iters.push(IterTy {
                    head: t,
                    kind: IterKind::Arr(ty),
                });
            }
            Ty::Dyn | Ty::Str => {
                let walk = format!("it{t}_d");
                self.declare(&walk, "SuperIter ", "{0}");
                let own = self.part(&it)?;
                self.note_count();
                self.note_impure();
                self.line(&format!("sup_iter_begin(&{walk}, {own});"));
                self.st.iters.push(IterTy {
                    head: t,
                    kind: IterKind::Dyn,
                });
            }
            t => return self.err(format!("iterating a {t:?}")),
        }
        Ok(())
    }

    /// `for @xs { it = … }` stores `xs` back in every round, and it is the same list all the time.
    fn stays_in_loop(&self, pc: usize, s: u16) -> bool {
        let ops = &self.chunk.ops;
        if !matches!(ops[pc - 1], Op::IterSetIt)
            || self.marks.is_some_and(|marks| marks.share.contains(&pc))
        {
            return false;
        }
        let Some(head) = self.st.iters.last().map(|it| it.head) else {
            return false;
        };
        let Op::IterNext(done) = ops[head] else {
            return false;
        };
        let stores_back = |at: usize| {
            matches!(ops[at], Op::StoreLocal(_)) && matches!(ops[at - 1], Op::IterSetIt)
        };
        self.iter_slot.get(&head) == Some(&s)
            && (head + 1..done as usize)
                .all(|at| stores_back(at) || !op_writes(self.chunk, at).contains(&s))
    }

    fn iter_next(&mut self, pc: usize, done: usize) -> Res<()> {
        let close = done.wrapping_sub(1);
        if !(close > pc
            && matches!(self.chunk.ops.get(close), Some(Op::Jump(t)) if *t as usize == pc))
        {
            return self.err("loop is not in structured for form");
        }
        let Some(top) = self.st.iters.last().cloned() else {
            return self.err("IterNext without iterator");
        };
        if top.head != pc {
            return self.err("IterNext/IterBegin mismatch");
        }
        let (init, cond) = match &top.kind {
            IterKind::Range { .. } => (format!("it{pc}_lo"), format!("it{pc}_hi")),
            IterKind::Arr(_) => ("0".into(), format!("it{pc}_n")),
            IterKind::Dyn => Default::default(),
        };
        self.out.push_str(&format!("/*@MARK{pc}@*/\n"));
        self.line(&if top.kind == IterKind::Dyn {
            format!("while (it{pc}_d.index < it{pc}_d.end) {{")
        } else {
            format!("for (int64_t i{pc} = {init}; i{pc} < {cond}; ++i{pc}) {{")
        });
        self.out.push_str(&format!("/*@OPEN{pc}@*/\n"));
        let explicit = std::mem::take(&mut self.par_next);
        let parent = self.loops.last().map(|f| f.head);
        let head_state = self.snapshot();
        self.loops.push(LoopFrame {
            head: pc,
            close,
            done,
            explicit_par: explicit,
            head_state,
            kind: top.kind,
            written: BTreeSet::new(),
            slot_writes: HashMap::new(),
            slot_reads: HashMap::new(),
            slot_rmw: HashMap::new(),
            stores: Vec::new(),
            loads: Vec::new(),
            impure: false,
            counts: false,
            early_exit: false,
            parent,
        });
        Ok(())
    }

    fn cur_loop(&self) -> Res<(usize, IterKind)> {
        match self.st.iters.last() {
            Some(it) => Ok((it.head, it.kind.clone())),
            None => self.err("iterator op outside a loop"),
        }
    }

    fn push_it(&mut self) -> Res<()> {
        let (t, kind) = self.cur_loop()?;
        match kind {
            IterKind::Range { .. } => {
                let mut v = V::new(Ty::I64, format!("i{t}"));
                v.lin = Some(Lin::var(t as u32));
                self.push(v);
            }
            IterKind::Arr(Ty::ArrEmpty) => {
                self.saw_bot = true;
                self.push(V::bot());
            }
            IterKind::Dyn => {
                let v = self.eager(Ty::Dyn, &format!("sup_iter_item(&it{t}_d)"));
                self.push(v);
            }
            IterKind::Arr(Ty::ArrEmpties) => self.push(V::empty_arr()),
            IterKind::Arr(ty) => {
                let elem = ty.elem().unwrap_or(Ty::I64);
                let root = self.iter_root.get(&t).copied().unwrap_or(0);
                self.note_load(root, Some(Lin::var(t as u32)));
                let e = format!("it{t}_a[i{t}]");
                let v = if ty.is_nested_arr() {
                    // Each row is an inline (pointer, length) pair; `it` views it in place.
                    self.lend_row(elem, &e, &[])
                } else if elem.is_struct() {
                    // peer `|*b|`: keep `it_a[i]` as a C lvalue so `it.f = …` stores in place.
                    let mut v = V::new(elem, e);
                    v.root = root;
                    v.deps = vec![ELEM_DEP];
                    v.elem_lv = true;
                    v
                } else if elem == Ty::Str {
                    self.lend(elem, &e, &[])
                } else {
                    self.eager(elem, &e)
                };
                self.push(v);
            }
        }
        Ok(())
    }

    fn push_index(&mut self) -> Res<()> {
        let (t, kind) = self.cur_loop()?;
        match kind {
            IterKind::Range { lo_cst, .. } => {
                let mut v = V::new(Ty::I64, format!("(i{t} - it{t}_lo)"));
                if let Some(lo) = lo_cst {
                    let mut l = Lin::var(t as u32);
                    l.off = lo.wrapping_neg();
                    v.lin = Some(l);
                    if lo == 0 {
                        v.a = format!("i{t}");
                    }
                }
                self.push(v);
            }
            IterKind::Dyn => {
                let v = self.eager(Ty::I64, &format!("sup_iter_index(&it{t}_d)"));
                self.push(v);
            }
            IterKind::Arr(_) => {
                let mut v = V::new(Ty::I64, format!("i{t}"));
                v.lin = Some(Lin::var(t as u32));
                self.push(v);
            }
        }
        Ok(())
    }

    /// The row `val` replaces the one in `place`, an element of a list of class `rows`.
    fn put_row(&mut self, rows: Ty, place: &str, val: &V) {
        let (new, old) = (self.elem_value(rows, val), self.fresh("e"));
        self.line(&format!(
            "{{ {} {old} = {place}; {place} = {new}; sup_drop({old}.p); }}",
            rows.c_elem()
        ));
    }

    fn iter_set_it(&mut self, pc: usize) -> Res<()> {
        let val = self.pop()?;
        let (t, kind) = self.cur_loop()?;
        if kind == IterKind::Dyn && val.ty != Ty::Bot {
            // The variable that gets the changed list lets go of it first: only then is the loop
            // the one that holds it.
            let Some(&Op::StoreLocal(s)) = self.chunk.ops.get(pc + 1) else {
                return self.err("a loop that changes a list inside another value");
            };
            let (list, _) = names(&format!("l{s}"), Ty::Dyn);
            let alone = self.st.locals[s as usize] == Ty::Dyn
                && self.own_slot(s, &list)
                && !self.vs.iter().any(|v| self.reads_slot(v, s));
            if !alone {
                return self.err("a loop that changes a list which something else holds");
            }
            let new = self.part(&val)?;
            self.line(&format!("super_put(&{list}, SUPER_NULL);"));
            let v = self.eager(Ty::Dyn, &format!("sup_iter_set(&it{t}_d, {new})"));
            self.push(v);
            return Ok(());
        }
        let IterKind::Arr(ty) = kind else {
            return self.err("IterSetIt on a range loop");
        };
        if ty == Ty::ArrEmpty || val.ty == Ty::Bot {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        let root = self.iter_root.get(&t).copied().unwrap_or(0);
        // Fields were already stored through `it_a[i]`.
        let slot = format!("it{t}_a[i{t}]");
        if val.elem_lv && val.a == slot {
            self.push(V::arr(ty, format!("it{t}_a"), format!("it{t}_n"), root));
            return Ok(());
        }
        let owns = ty.elem().is_some_and(|e| self.owns(e));
        if owns || ty.elem().is_some_and(Ty::is_struct) {
            self.elems_change();
        }
        self.note_store(root, Some(Lin::var(t as u32)));
        if ty.is_nested_arr() {
            let ty = match (ty, val.ty) {
                (Ty::ArrEmpties, Ty::ArrI64) => Ty::ArrAI,
                _ => ty,
            };
            let val = self.as_row(val, ty);
            if ty == Ty::ArrEmpties && val.ty == Ty::ArrEmpty {
                self.push(V::arr(ty, format!("it{t}_a"), format!("it{t}_n"), root));
                return Ok(());
            }
            if ty.elem() != Some(val.ty) {
                return self.err(format!("{:?} stored into {ty:?}", val.ty));
            }
            self.note_count();
            self.put_row(ty, &slot, &val);
            self.push(V::arr(ty, format!("it{t}_a"), format!("it{t}_n"), root));
            return Ok(());
        }
        let e = self.store_elem_expr(ty, &val)?;
        let code = self.put_code(&slot, val.ty, &e, None, owns);
        self.line(&code);
        self.push(V::arr(ty, format!("it{t}_a"), format!("it{t}_n"), root));
        Ok(())
    }

    /// The walk over `it{head}_a` ends here.
    fn end_iter(&mut self, pc: usize, it: &IterTy) -> Res<()> {
        if let IterKind::Arr(ty) = it.kind
            && ty != Ty::ArrEmpty
        {
            let name = format!("it{}_a", it.head);
            self.settle_refs(pc, &name)?;
            let code = self.drop_code(ty, &name, &format!("it{}_n", it.head));
            self.line(&code);
        }
        if it.kind == IterKind::Dyn {
            self.line(&format!("sup_iter_end(&it{}_d);", it.head));
        }
        Ok(())
    }

    /// Close the `for` opened at `frame.head` when the walker reaches its back-edge `Jump`.
    fn close_loop(&mut self) -> Res<()> {
        if self.live {
            let frame = self.loops.last().ok_or("loop close without frame")?;
            let (head, is_arr) = (frame.head, matches!(frame.kind, IterKind::Arr(_)));
            if is_arr {
                self.settle_refs(head, &format!("it{head}_a"))?;
            }
            self.popped.clear();
            self.materialize_all();
            self.flush();
            let (mut code, emptied) = self.leftovers();
            let mut snap = self.snapshot();
            for name in &emptied {
                snap.held.remove(name);
            }
            // Back-edge arrival at the head merges into the head state.
            let head_t = self.target_state.get(&head).cloned();
            let (coerce, cur) = match head_t {
                Some(t) => self.coerce_to(head, &snap, &t)?,
                None => (String::new(), snap),
            };
            code.push_str(&coerce);
            if !code.is_empty() {
                let c = code.trim_end().to_string();
                self.line(&c);
            }
            self.record_arrival(head, cur)?;
        }
        let frame = self.loops.pop().ok_or("loop close without frame")?;
        self.finish_close(frame)
    }

    fn finish_close(&mut self, mut frame: LoopFrame) -> Res<()> {
        let _ = writeln!(self.out, "/*@CLOSE{}@*/", frame.head);
        self.line("}");
        if let IterKind::Arr(ty) = frame.kind
            && ty != Ty::ArrEmpty
        {
            let it = format!("it{}", frame.head);
            let code = self.drop_code(ty, &format!("{it}_a"), &format!("{it}_n"));
            self.line(&code);
        }
        if frame.kind == IterKind::Dyn {
            self.line(&format!("sup_iter_end(&it{}_d);", frame.head));
        }
        // Loop exit must see back-edge refinements (e.g. ArrEmpty → ArrI64 from
        // `xs = arr_push(xs, …)`), not only the entry snapshot.
        let mut exit = self
            .next_target
            .get(&frame.head)
            .cloned()
            .or_else(|| self.target_state.get(&frame.head).cloned())
            .unwrap_or_else(|| frame.head_state.clone());
        if exit.iters.len() < frame.head_state.iters.len() {
            exit = frame.head_state.clone();
        }
        exit.iters.pop();
        let exit_snapshot = exit.clone();
        let (code, cur) = match self.target_state.get(&frame.done).cloned() {
            Some(t) => self.coerce_to(frame.done, &exit_snapshot, &t)?,
            None => (String::new(), exit_snapshot),
        };
        if !code.is_empty() {
            let c = code.trim_end().to_string();
            self.line(&c);
        }
        self.record_arrival(frame.done, cur)?;
        self.live = false;
        let decision = self.decide_share(&mut frame);
        match decision {
            Ok(p) => {
                self.shares.insert(frame.head, (Some(p), frame.parent));
            }
            Err(reason) => {
                self.shares.insert(frame.head, (None, frame.parent));
                if frame.explicit_par {
                    self.serial_notes.insert(frame.head, reason);
                }
            }
        }
        Ok(())
    }

    /// Prove that the rounds of the loop can run at the same time.
    fn decide_share(&mut self, fr: &mut LoopFrame) -> Result<Shared, String> {
        if fr.impure {
            return Err("body has side effects (I/O, globals, boxed calls)".into());
        }
        if fr.counts && !fr.explicit_par {
            return Err("auto-parallel skips bodies that hold or make values in memory".into());
        }
        if fr.early_exit {
            return Err("body exits the loop early (break/return)".into());
        }
        let head = fr.head;
        let exposed = exposed_reads(self.chunk, head + 1, fr.close, self.nslots);
        let mut reductions: Vec<String> = Vec::new();
        let mut slots: Vec<u16> = fr.slot_writes.keys().copied().collect();
        slots.sort_unstable();
        for s in slots {
            let w = fr.slot_writes[&s];
            if !exposed.contains(&s) {
                if slot_live_after(self.chunk, fr.done, s, self.end, self.nslots) {
                    return Err(format!("private scalar r{s} is live after the loop"));
                }
                continue;
            }
            let reads = fr.slot_reads.get(&s).copied().unwrap_or(0);
            let rmw = fr.slot_rmw.get(&s).copied().unwrap_or(0);
            if !(w > 0 && reads == rmw && rmw == w) {
                return Err(format!("loop-carried scalar r{s}"));
            }
            let ty = fr.head_state.locals[s as usize];
            let ok_ty = ty == Ty::I64 || (ty == Ty::F64 && fr.explicit_par);
            if !ok_ty {
                return Err(format!("reduction r{s} has class {ty:?}"));
            }
            let prefix = format!("l{s}_");
            let n = fr
                .written
                .iter()
                .filter(|nm| nm.starts_with(&prefix) && !nm[prefix.len()..].contains('_'))
                .count();
            if n != 1 {
                return Err(format!("reduction r{s} changes class inside the loop"));
            }
            reductions.push(format!("l{s}_{}", ty.suffix()));
        }
        // Nobody else sees an array that a round makes.
        let made = ALLOC_ROOT + head as u32..=ALLOC_ROOT + fr.close as u32;
        // Memory: every written array must be touched at one injective index per iteration.
        let mut store_lin: HashMap<u32, Option<Lin>> = HashMap::new();
        for (root, lin) in fr.stores.iter().filter(|(root, _)| !made.contains(root)) {
            if *root == UNKNOWN_ROOT || *root == 0 {
                return Err("store through an array of unknown identity".into());
            }
            let Some(l) = lin else {
                return Err("store index is not affine in the loop variable".into());
            };
            if l.terms.len() != 1 || l.terms[0].0 != head as u32 || l.terms[0].1 == 0 {
                return Err("store index is not injective in the loop variable".into());
            }
            match store_lin.get(root) {
                Some(Some(prev)) if prev != l => {
                    return Err("array written at several indices per iteration".into());
                }
                _ => {
                    store_lin.insert(*root, Some(l.clone()));
                }
            }
        }
        if !store_lin.is_empty() {
            for (root, lin) in fr.loads.iter().filter(|(root, _)| !made.contains(root)) {
                if *root == UNKNOWN_ROOT || *root == 0 {
                    return Err("read of an array of unknown identity".into());
                }
                if let Some(Some(sl)) = store_lin.get(root)
                    && lin.as_ref() != Some(sl)
                {
                    return Err("array read at an index other than the one written".into());
                }
            }
        }
        if !fr.explicit_par {
            if reductions.is_empty() {
                return Err("auto-parallel requires a `+` reduction".into());
            }
            if fr.parent.is_some() {
                return Err("auto-parallel skips nested loops".into());
            }
        }
        // Locals that own memory start each iteration empty and end it released.
        let own: Vec<(String, Ty)> = fr
            .written
            .iter()
            .filter(|n| n.starts_with('l'))
            .filter_map(|n| self.owners.get(n).map(|ty| (n.clone(), *ty)))
            .collect();
        // The threads are only called when a loop runs for a while, but its function stands in the
        // way of other optimizations. Without `par`, only a long loop is worth that.
        if !fr.explicit_par {
            let IterKind::Range {
                lo_cst: Some(lo),
                hi_cst: Some(hi),
            } = &fr.kind
            else {
                return Err("auto-parallel requires a constant trip count".into());
            };
            if hi.wrapping_sub(*lo) < AUTO_PAR_MIN_TRIP {
                return Err("auto-parallel skips short loops".into());
            }
        }
        Ok(Shared {
            sums: reductions,
            counts: fr.counts,
            own,
        })
    }

    // ----- calls ------------------------------------------------------------------------

    /// A call of `fi` is written in place, so no instance of it tells what it gets here.
    fn note_lists(&mut self, fi: usize, args: &[V]) {
        for (p, arg) in args.iter().enumerate() {
            if arg.ty == Ty::ArrEmpty || self.plan.holds_arr(arg.ty) {
                self.lists_in_place.insert((fi, p as u16));
            }
        }
    }

    fn call(&mut self, pc: usize, fi: usize, arity: usize, wb: Option<usize>) -> Res<()> {
        self.has_calls = true;
        let mut args = self.pop_args_or_none(arity)?;
        let called = &self.chunk.functions[fi];
        let (tags, lent) = (called.param_tags.clone(), called.mut_params.clone());
        for (p, arg) in args.iter_mut().enumerate() {
            // Only a parameter that may be anything takes what may be missing.
            let open = tags.get(p).is_none_or(|tag| *tag == CTag::Dyn);
            if !open || lent.get(p).is_some_and(|lent| *lent) {
                *arg = self.whole(arg.clone())?;
            }
        }
        if args.iter().any(|a| a.ty == Ty::Bot) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        if wb.is_none()
            && arity == 2
            && (args[0].ty == Ty::ArrEmpty || args[0].ty.is_arr())
            && self.is_push_forwarder(fi)
        {
            // `arr_push(a, v)` is a thin wrapper over `host.sys_arr_push`: lower it as the
            // intrinsic so the caller's `x = arr_push(x, v)` grows `x` in place.
            self.note_lists(fi, &args);
            return self.arr_push(pc, self.stored_next(pc), args);
        }
        if let Some(wb) = wb
            && let Some(&[(slot, 0)]) = self.chunk.mut_writebacks.get(wb).map(Vec::as_slice)
            && arity == 2
            && (args[0].ty == Ty::ArrEmpty || args[0].ty.is_arr())
            && self.is_push_method(fi)
        {
            // The method of `stdlib/core/list.sr`: the array grows where it is.
            self.note_lists(fi, &args);
            self.arr_push(pc, Some(slot), args)?;
            let grown = self.pop()?;
            self.store_local_at(pc, slot, grown)?;
            self.push(V::unit());
            return Ok(());
        }
        if let Some(wb) = wb
            && let Some(&[(slot, 0)]) = self.chunk.mut_writebacks.get(wb).map(Vec::as_slice)
            && args[0].ty.is_arr()
            && let Some(kept) = self.truncates(fi)
        {
            // `clear` and `truncate` of the same file: the variable gets another length.
            self.note_lists(fi, &args);
            let kept = match kept {
                Op::LoadConst(c) => self.const_v(pc, c)?,
                _ => args[1].clone(),
            };
            self.arr_cut(pc, Some(slot), &args[0], &kept)?;
            let rest = self.pop()?;
            self.store_local_at(pc, slot, rest)?;
            self.push(V::unit());
            return Ok(());
        }
        let wbs: Vec<(u16, u16)> = wb
            .and_then(|w| self.chunk.mut_writebacks.get(w))
            .cloned()
            .unwrap_or_default();
        for (p, arg) in args.iter_mut().enumerate() {
            if let Some((slot, _)) = wbs.iter().find(|(_, param)| *param as usize == p)
                && (arg.ty == Ty::Unit
                    || arg.ty == Ty::Dyn && self.st.locals[*slot as usize] != Ty::Dyn)
            {
                // The function may put a value where `none` is now.
                let general = self.part(arg)?;
                let general = self.eager(Ty::Dyn, &general);
                self.store_local(*slot, general)?;
                *arg = self.load_local(*slot)?;
                continue;
            }
            // `[]` is what the parameter says it is.
            let tag = self.chunk.functions[fi].param_tags.get(p).copied();
            let held = match tag {
                Some(CTag::I64) => Some(Held::Int),
                Some(CTag::F64) => Some(Held::Float),
                Some(CTag::Bool) => Some(Held::Bool),
                Some(CTag::Str) => Some(Held::Str),
                _ => None,
            };
            if arg.ty == Ty::Dyn
                && !wbs.iter().any(|(_, param)| *param as usize == p)
                && let Some(held) = held
            {
                // The parameter takes nothing else.
                self.push(arg.clone());
                self.hold(held, false)?;
                *arg = self.pop()?;
                continue;
            }
            let declared = tag.and_then(Ty::from_tag).filter(|ty| ty.is_arr());
            if arg.ty == Ty::Dyn
                && let Some(list @ (Ty::ArrI64 | Ty::ArrF64)) = declared
                && !wbs.iter().any(|(_, param)| *param as usize == p)
                && let Some(typed) = self.list_of_numbers(fi, p as u16, arg, list)
            {
                *arg = typed;
                continue;
            }
            if declared == Some(BYTES) && arg.ty.is_bytes() {
                arg.ty = BYTES;
                let lent = wbs.iter().find(|(_, param)| *param as usize == p);
                if let Some(slot) = lent.map(|(slot, _)| *slot as usize)
                    && matches!(self.st.locals[slot], Ty::Bytes(_))
                {
                    self.st.locals[slot] = BYTES;
                }
            }
            if arg.ty == Ty::ArrEmpty
                && let Some(ty) = declared
            {
                *arg = self.eager_arr(ty, "nullptr", "0", UNKNOWN_ROOT);
                if let Some((slot, _)) = wbs.iter().find(|(_, param)| *param as usize == p) {
                    self.store_local(*slot, arg.clone())?;
                    *arg = self.load_local(*slot)?;
                }
            }
        }
        for (p, arg) in args.iter_mut().enumerate() {
            let lent = wbs.iter().find(|(_, param)| *param as usize == p);
            if lent.is_none() {
                *arg = self.settled_empty(arg.clone())?;
            }
            // Without a number anywhere, one class is as good as another.
            if arg.ty == Ty::ArrEmpties && self.plan.empty_reads_zero {
                *arg = self.with_rows(arg.clone(), Ty::ArrAI);
                if let Some((slot, _)) = lent {
                    self.store_local(*slot, arg.clone())?;
                    *arg = self.load_local(*slot)?;
                }
            }
        }
        if args
            .iter()
            .any(|a| matches!(a.ty, Ty::ArrEmpty | Ty::ArrEmpties))
        {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        self.widen_args(pc, fi, &mut args, &wbs)?;
        let classes = |args: &[V]| args.iter().map(|a| a.ty).collect::<Vec<Ty>>();
        let mut id = self.plan.request(fi, &classes(&args));
        for (slot, param) in &wbs {
            let Some(id) = &mut id else { break };
            let arg = &mut args[*param as usize];
            if self.plan.insts[*id].params[*param as usize] != Ty::Dyn || arg.ty == Ty::Dyn {
                continue;
            }
            let general = self.general(arg)?;
            self.store_local(*slot, general)?;
            *arg = self.load_local(*slot)?;
        }
        match id {
            Some(id) => {
                self.plan.needs.insts.insert(id);
                self.call_unboxed(fi, id, args, &wbs)?;
                self.capture_status(pc, id)
            }
            None => self.call_boxed(pc, fi, args, &wbs),
        }
    }

    /// After a call to a fallible / optional instance: move `sup_err_msg` into a local so the
    /// next nested call cannot clobber it. The status stays attached to the result only when
    /// the very next ops consume it (`or` / `or err` probe, tail `return`, or a discarding
    /// `Pop`); any other use sees a general value.
    fn capture_status(&mut self, pc: usize, id: usize) -> Res<()> {
        let (fails, nones) = (self.plan.insts[id].fails, self.plan.insts[id].nones);
        if !(fails || nones) || self.vs.last().is_none_or(|v| v.ty == Ty::Bot) {
            return Ok(());
        }
        self.note_impure();
        let e = self.fresh("e");
        self.declare(&e, "const char *", "nullptr");
        self.note_write_var(&e);
        self.line(&format!("{e} = sup_err_msg; sup_err_msg = nullptr;"));
        self.give(&e, Ty::Str);
        let ops = &self.chunk.ops;
        let probe = match ops.get(pc + 2) {
            Some(Op::IsAbsent) => true,
            Some(Op::CallHost(s, 1)) => {
                let raw = self.interner.resolve(*s);
                raw.strip_prefix("host.").unwrap_or(raw) == "__is_err"
            }
            _ => false,
        };
        let next = ops.get(pc + 1);
        let checked = matches!(next, Some(Op::Return)) || (matches!(next, Some(Op::Dup)) && probe);
        let discarded = matches!(next, Some(Op::Pop));
        if checked {
            if let Some(top) = self.vs.last_mut() {
                top.ferr = e;
                top.fnone = nones;
                top.ffails = fails;
            }
            return Ok(());
        }
        if discarded {
            return Ok(());
        }
        // Kept for later.
        let mut value = self.pop()?;
        (value.ferr, value.fnone, value.ffails) = (e.clone(), nones, fails);
        if let Some(made) = self.as_optional(&value) {
            self.push(made);
            return Ok(());
        }
        value.ferr.clear();
        if value.ty == Ty::Top {
            self.push(value);
            return Ok(());
        }
        let absent = self.take(&V::new(Ty::Str, e.clone()));
        let value = self.part(&value)?;
        let v = self.eager(Ty::Dyn, &format!("({e} ? sup_absent({absent}) : {value})"));
        self.push(v);
        Ok(())
    }

    fn call_unboxed(
        &mut self,
        fi: usize,
        id: usize,
        mut args: Vec<V>,
        wbs: &[(u16, u16)],
    ) -> Res<()> {
        let params = self.plan.insts[id].params.clone();
        let mut_p = self.chunk.functions[fi].mut_params.clone();
        let is_mut = |i: usize| mut_p.get(i).copied().unwrap_or(false);
        let replaced = self.plan.insts[id].replaced.clone();
        let cname = inst_c_name(&self.plan.insts[id], id);
        // Spill pending reads of locals the callee may write through `@` pointers.
        // Skip array-element lvalues (`&bodies[i]`): materializing would copy the Body out.
        let mut written: Vec<u16> = Vec::new();
        for (i, p) in params.iter().enumerate() {
            if is_mut(i)
                && (!p.is_arr() || replaced.contains(&i))
                && let Some((slot, _)) = wbs.iter().find(|(_, p)| *p as usize == i)
            {
                if self.st.lelem[*slot as usize].is_some() {
                    continue;
                }
                self.materialize_dep(*slot);
                written.push(*slot);
            }
        }
        if self.plan.insts[id].impure || self.plan.insts[id].writes_mem || mut_p.iter().any(|m| *m)
        {
            self.elems_change();
            written.push(ELEM_DEP);
        }
        if self.plan.insts[id].counts {
            self.note_count();
        }
        // The callee borrows by-value arguments. One that it may release by replacing the
        // original gets a hold first.
        for (i, a) in args.iter_mut().enumerate() {
            if is_mut(i) || !self.owns(a.ty) || !written.iter().any(|s| self.reads_slot(a, *s)) {
                continue;
            }
            let own = self.hold_expr(a.ty, &a.a);
            *a = if a.ty.is_arr() {
                self.eager_arr(a.ty, &own, &a.b, a.root)
            } else {
                self.eager(a.ty, &own)
            };
        }
        let mut cargs: Vec<String> = Vec::new();
        let mut written_slots: Vec<u16> = Vec::new();
        for (i, (a, pty)) in args.iter().zip(&params).enumerate() {
            match *pty {
                Ty::Unit => {}
                Ty::I64 | Ty::F64 | Ty::Bool if is_mut(i) => {
                    let slot = wbs.iter().find(|(_, p)| *p as usize == i).map(|(s, _)| *s);
                    let target = match slot {
                        Some(s) if self.st.locals[s as usize] == *pty => {
                            let (n, _) = self.declare_pair(&format!("l{s}"), *pty);
                            written_slots.push(s);
                            n
                        }
                        Some(_) => {
                            return self.err("`@` argument of another class than its variable");
                        }
                        None => {
                            let t = self.fresh("tmp");
                            self.declare(&t, &pty.cty(), pty.zero());
                            let e = self.conv(a, *pty)?;
                            self.assign(&t, &e);
                            t
                        }
                    };
                    cargs.push(format!("&{target}"));
                }
                t @ (Ty::Str | Ty::Struct(_) | Ty::Dyn) if is_mut(i) => {
                    if a.ty != t {
                        return self.err("`@` argument class mismatch");
                    }
                    let slot = wbs.iter().find(|(_, p)| *p as usize == i).map(|(s, _)| *s);
                    // peer `resolve(&bodies[i], …)`: pass the live element address when the
                    // `@` place is an array-element lvalue — no Body copy / IndexSet writeback.
                    if let Some(s) = slot
                        && self.st.locals[s as usize] == t
                        && let Some(elem) = self.st.lelem[s as usize].clone()
                    {
                        self.forget_field(&elem.a);
                        cargs.push(format!("&({})", elem.a));
                        continue;
                    }
                    let target = match slot {
                        Some(s) if self.st.locals[s as usize] == t => {
                            let (n, _) = self.declare_pair(&format!("l{s}"), t);
                            self.note_param_write(s);
                            // Seed from the stack arg when the slot was only an elem alias before.
                            if a.a != n {
                                let new = self.take(a);
                                self.put_local(&n, t, &new, None);
                            }
                            if self.owns(t) {
                                self.owned.retain(|(name, _)| *name != n);
                                self.st.held.insert(n.as_str(), t);
                            }
                            written_slots.push(s);
                            n
                        }
                        Some(_) => {
                            return self.err("`@` argument of another class than its variable");
                        }
                        None => {
                            let own = self.take(a);
                            self.eager(t, &own).a
                        }
                    };
                    cargs.push(format!("&{target}"));
                }
                Ty::I64 | Ty::F64 | Ty::Bool => cargs.push(self.conv(a, *pty)?),
                Ty::Str | Ty::Dyn | Ty::Struct(_) | Ty::Opt(_) => {
                    if a.ty != *pty {
                        return self.err("argument class mismatch");
                    }
                    cargs.push(if self.plan.takes_over(fi, i, *pty) {
                        self.take(a)
                    } else {
                        a.a.clone()
                    });
                }
                t if t.is_arr() && replaced.contains(&i) => {
                    if a.ty != t {
                        return self.err("array argument class mismatch");
                    }
                    let slot = wbs.iter().find(|(_, p)| *p as usize == i).map(|(s, _)| *s);
                    let (list, len) = match slot {
                        Some(s) if self.st.locals[s as usize] == t => {
                            if self.is_mut_param_slot(s as usize) {
                                return self.replace_list(s as usize);
                            }
                            let (n, len, cap) = self.declare_arr_vars(&format!("l{s}"), t);
                            self.note_param_write(s);
                            if a.a != n {
                                let new = self.take(a);
                                self.put_local(&n, t, &new, Some(&a.b));
                            }
                            self.owned.retain(|(name, _)| *name != n);
                            self.st.held.insert(n.as_str(), t);
                            for var in [&n, &len, &cap] {
                                self.note_write_var(var);
                            }
                            written_slots.push(s);
                            (n, len)
                        }
                        Some(_) => {
                            return self.err("`@` argument of another class than its variable");
                        }
                        None => {
                            let own = self.take(a);
                            let v = self.eager_arr(t, &own, &a.b, UNKNOWN_ROOT);
                            (v.a, v.b)
                        }
                    };
                    cargs.push(format!("&{list}"));
                    cargs.push(format!("&{len}"));
                }
                t if t.is_arr() => {
                    if a.ty != t {
                        return self.err("array argument class mismatch");
                    }
                    cargs.push(a.a.clone());
                    cargs.push(a.b.clone());
                }
                t => return self.err(format!("cannot pass {t:?}")),
            }
        }
        for s in &written_slots {
            self.note_slot_write(*s, false);
            let su = *s as usize;
            self.st.lcst[su] = None;
            self.st.llin[su] = None;
            let written = names(&format!("l{s}"), self.st.locals[su]).0;
            self.forget_field(&format!("{written}."));
        }
        self.callees.insert(id);
        let callee_ret = self.plan.insts[id].ret;
        let (c_impure, c_mem) = (self.plan.insts[id].impure, self.plan.insts[id].writes_mem);
        if c_impure || c_mem {
            for f in &mut self.loops {
                f.impure = true;
            }
        }
        let call = format!("{cname}({})", cargs.join(", "));
        let result = match callee_ret {
            Ty::Bot => {
                self.saw_bot = true;
                self.line(&format!("{call};"));
                V::bot()
            }
            Ty::Unit => {
                self.line(&format!("{call};"));
                V::unit()
            }
            Ty::Top => {
                self.line(&format!("{call};"));
                V::top()
            }
            ty if ty.is_arr() => {
                let mut v = self.array_from(ty, &cname, cargs, UNKNOWN_ROOT);
                v.from_call = Some(id);
                if let Some(p) = self.plan.insts[id].returns_param {
                    v.root = args[p].root;
                }
                v
            }
            ty => self.eager(ty, &call),
        };
        for (i, a) in args.iter().enumerate() {
            let slot = wbs.iter().find(|(_, p)| *p as usize == i).map(|(s, _)| *s);
            let Some(s) = slot.filter(|_| is_mut(i) && a.ty.is_arr() && !replaced.contains(&i))
            else {
                continue;
            };
            // The callee worked on the array where it is, and the variable has it back.
            let name = names(&format!("l{s}"), a.ty).0;
            if a.a == name {
                self.owned.retain(|(n, _)| *n != name);
            } else if self.st.locals[s as usize] == a.ty && !self.is_mut_param_slot(s as usize) {
                let new = self.take(a);
                self.put_local(&name, a.ty, &new, Some(&a.b));
                if a.arr_field.is_empty() {
                    self.st.lfield.remove(&(s as usize));
                } else {
                    let field = a.arr_field.as_str().into();
                    self.st.lfield.insert(s as usize, field);
                }
                self.st.lroot[s as usize] = a.root;
                let cap = cap_name(&name);
                self.declare(&cap, "int64_t ", "0");
                self.note_write_var(&cap);
                self.assign(&cap, if a.c.is_empty() { &a.b } else { &a.c });
            } else {
                self.hand_back(s, a)?;
            }
        }
        for s in &written_slots {
            let su = *s as usize;
            let ty = self.st.locals[su];
            let (name, len) = names(&format!("l{s}"), ty);
            self.rewritten(&name);
            if ty.is_arr() {
                let spare = format!("sup_spare({name}, {len}, sizeof({}))", ty.c_elem());
                self.assign(&cap_name(&name), &spare);
                self.st.lelem[su] = None;
                self.st.lfield.remove(&su);
                self.st.lcall[su] = None;
                self.st.lroot[su] = UNKNOWN_ROOT;
            }
        }
        self.push(result);
        Ok(())
    }

    /// The new array that the C function `f` returns, with its length behind the last argument.
    fn array_from(&mut self, ty: Ty, f: &str, mut cargs: Vec<String>, root: u32) -> V {
        let base = self.fresh("t");
        let (pa, pb) = self.declare_pair(&base, ty);
        self.note_write_var(&pb);
        cargs.push(format!("&{pb}"));
        self.assign(&pa, &format!("{f}({})", cargs.join(", ")));
        self.give(&pa, ty);
        V::arr(ty, pa, pb, root)
    }

    fn call_boxed(&mut self, pc: usize, fi: usize, args: Vec<V>, wbs: &[(u16, u16)]) -> Res<()> {
        self.note_impure();
        self.note_count();
        self.elems_change();
        self.dyn_calls.insert(fi);
        let fname = fn_boxed_name(self.chunk, self.interner, fi);
        let arr = self.fresh("bargs");
        let n = args.len();
        self.line(&format!("SuperVal {arr}[{}];", n.max(1)));
        for (i, a) in args.iter().enumerate() {
            let boxed = self.box_shared(a)?;
            self.line(&format!("{arr}[{i}] = {boxed};"));
        }
        self.drop_dead(pc);
        let callee = &self.chunk.functions[fi];
        let is_main = callee.owner.is_none() && self.interner.resolve(callee.name) == "main";
        let rv = if self.is_module && is_main {
            // Module scripts call boxed `+main`; keep its SuperVal for process exit.
            let exit = "module_exit".to_string();
            self.declare(&exit, "SuperVal ", "SUPER_NULL");
            self.line(&format!("super_put(&{exit}, {fname}({arr}, {n}));"));
            self.module_exit = Some(exit.clone());
            // `main` is followed by a look at its result.
            match self.chunk.ops.get(pc + 1) {
                Some(Op::Dup) => V::new(Ty::Dyn, exit),
                _ => V::unit(),
            }
        } else {
            let call = format!("{fname}({arr}, {n})");
            // A number that is declared is one, so what follows need not run boxed as well.
            match self.chunk.functions[fi].ret_tag {
                CTag::I64 => self.eager(Ty::I64, &format!("super_as_i({call})")),
                CTag::F64 => self.eager(Ty::F64, &format!("super_as_f({call})")),
                CTag::Bool => self.eager(Ty::Bool, &format!("(super_truthy({call}) != 0)")),
                _ => {
                    let apart = self.apart(&args, &call);
                    self.eager(Ty::Dyn, &apart)
                }
            }
        };
        // The callee hands its `@` parameters back.
        let mut kept: HashSet<u16> = HashSet::new();
        for (slot, pi) in wbs {
            let su = *slot as usize;
            let mut ty = self.st.locals[su];
            if matches!(ty, Ty::ArrEmpty | Ty::Unit | Ty::Range) && !self.is_mut_param_slot(su) {
                // It had no variable, or one of another kind.
                ty = Ty::Dyn;
                self.st.locals[su] = ty;
            }
            if !ty.has_repr() || ty == Ty::Range {
                continue;
            }
            // Boxed code may have stored any other kind of value there, or added fields.
            let declared = match self.chunk.functions[fi].param_tags.get(*pi as usize) {
                Some(CTag::I64) => ty == Ty::I64,
                Some(CTag::F64) => ty == Ty::F64,
                Some(CTag::Bool) => ty == Ty::Bool,
                Some(CTag::Str) => ty == Ty::Str,
                Some(CTag::ArrI64) => ty == Ty::ArrI64,
                Some(CTag::ArrF64) => ty == Ty::ArrF64,
                Some(CTag::ArrNum(num)) => ty == Ty::ArrN(*num),
                _ => false,
            };
            if self.is_mut_param_slot(su) && ty.is_arr() {
                return self.replace_list(su);
            }
            self.materialize_dep(*slot);
            self.note_param_write(*slot);
            if !declared && ty != Ty::Dyn {
                if self.is_mut_param_slot(su) || self.is_replaced(su) {
                    return self.err("`@` parameter passed on to boxed code");
                }
                let (var, n) = names(&format!("l{slot}"), ty);
                if self.st.held.contains_key(&var) {
                    let code = self.drop_code(ty, &var, &n);
                    self.line(&code);
                    self.empty_local(&var, ty);
                }
                self.forget_field(&format!("{var}."));
                self.note_slot_write(*slot, false);
                ty = Ty::Dyn;
                self.st.locals[su] = ty;
            }
            let mut src = format!("{arr}[{pi}]");
            // Everything but a number takes the value over, also a struct of plain numbers.
            if !ty.is_scalar() && !kept.insert(*pi) {
                src = format!("super_clone({src})");
            }
            self.st.lelem[su] = None;
            self.st.lfield.remove(&su);
            self.st.lcall[su] = None;
            let mut held = std::mem::take(&mut self.st.held);
            let code = if ty == Ty::Dyn {
                let (var, _) = self.declare_pair(&format!("l{slot}"), ty);
                let filled = held.insert(var.clone(), ty).is_some();
                self.note_write_var(&var);
                Ok(self.put_code(&var, ty, &src, None, filled))
            } else {
                self.unbox_local(&src, *slot, ty, &mut held)
            };
            self.st.held = held;
            self.line(code?.trim_end());
            let var = names(&format!("l{slot}"), ty).0;
            self.owned.retain(|(name, _)| *name != var);
            self.forget_field(&format!("{var}."));
            self.note_slot_write(*slot, false);
            self.st.lcst[su] = None;
            self.st.llin[su] = None;
        }
        let analysis = self.plan.analysis;
        for p in 0..n as u16 {
            if analysis.summary.is_owned(fi, p) && !kept.contains(&p) {
                self.line(&format!("super_drop({arr}[{p}]);"));
            }
        }
        self.push(rv);
        Ok(())
    }

    /// Box `v` for a runtime function that only looks at it.
    fn box_lent(&mut self, v: &V) -> Res<String> {
        Ok(match v.ty {
            Ty::I64 | Ty::F64 | Ty::Bool | Ty::Str => box_expr_of(v.ty, &v.a),
            Ty::Dyn => v.a.clone(),
            Ty::Unit => "SUPER_NULL".to_string(),
            _ => {
                let made = self.box_shared(v)?;
                self.eager(Ty::Dyn, &made).a
            }
        })
    }

    /// Box `v` for general code whose result goes through [`Lower::apart`].
    fn box_shared(&mut self, v: &V) -> Res<String> {
        match v.ty {
            Ty::ArrI64 => Ok(format!("sup_share_ai({}, {})", v.a, v.b)),
            Ty::ArrF64 => Ok(format!("sup_share_af({}, {})", v.a, v.b)),
            _ => self.box_given(v),
        }
    }

    /// The general value `made` of code that got `args`: a list of numbers among those may be a
    /// part of it, and needs storage of its own.
    fn apart(&self, args: &[V], made: &str) -> String {
        if args.iter().any(|a| matches!(a.ty, Ty::ArrI64 | Ty::ArrF64)) {
            return format!("super_apart({made})");
        }
        made.to_string()
    }

    /// General code may call the function values in one of class `ty`.
    fn note_functions(&mut self, ty: Ty) {
        self.plan
            .functions_in(ty, &mut Vec::new(), &mut self.dyn_calls);
    }

    /// Box `v` for boxed code, which takes the result over. Dense numeric arrays share their
    /// storage until one side writes; other arrays are copied.
    fn box_given(&mut self, v: &V) -> Res<String> {
        self.note_count();
        self.note_functions(v.ty);
        Ok(match v.ty {
            Ty::Str => {
                let text = self.take(v);
                box_expr_of(v.ty, &text)
            }
            Ty::Dyn => self.take(v),
            Ty::ArrEmpty => self.part(v)?,
            Ty::Struct(id) if self.plan.boxable(id) => format!("sup_box_s{id}({})", v.a),
            Ty::Opt(Part::Struct(id)) if !self.plan.boxable(id) => {
                return self.err(format!("cannot box {:?} for a boxed call", v.ty));
            }
            Ty::Opt(part) => format!("sup_box_{}({})", part.name(), v.a),
            Ty::ArrStruct(id) if !self.plan.boxable(id) => {
                return self.err(format!("cannot box {:?} for a boxed call", v.ty));
            }
            Ty::ArrI64 | Ty::ArrF64 if let Some(own) = self.take_owned(v) => {
                let class = if v.ty == Ty::ArrF64 { "af" } else { "ai" };
                format!("sup_give_{class}({own}, {})", v.b)
            }
            Ty::Bytes(false) => return self.err("bytes, or a list of `u8`"),
            t if t.is_iter_arr() => box_list(t, &v.a, &v.b),
            Ty::I64 | Ty::F64 | Ty::Bool | Ty::Unit => self.box_lent(v)?,
            Ty::Range => format!("super_range({}, {})", v.a, v.b),
            t => return self.err(format!("cannot box {t:?} for a boxed call")),
        })
    }

    // ----- growable arrays --------------------------------------------------------------

    /// Is `fi` exactly `f(a, v) => host.sys_arr_push(a, v)` (e.g. `std.core.collections.arr_push`)?
    fn is_push_forwarder(&self, fi: usize) -> bool {
        let host = super::ownership::forwarded(self.chunk, fi);
        host.is_some_and(|sym| {
            let raw = self.interner.resolve(sym);
            raw.strip_prefix("host.").unwrap_or(raw) == "sys_arr_push"
        })
    }

    /// Is `fi` exactly `f(@a, …) { a = host.sys_arr_truncate(a, n) }`, with a constant or its second
    /// parameter for `n`? Answers the op that loads `n`.
    fn truncates(&self, fi: usize) -> Option<Op> {
        let entry = self.chunk.functions[fi].entry as usize;
        let [
            Op::LoadLocal(0),
            kept @ (Op::LoadLocal(1) | Op::LoadConst(_)),
            Op::CallHost(host, 2),
            Op::StoreLocal(0),
            Op::LoadConst(none),
            Op::Return,
            ..,
        ] = self.chunk.ops.get(entry..)?
        else {
            return None;
        };
        let raw = self.interner.resolve(*host);
        let found = raw.strip_prefix("host.").unwrap_or(raw) == "sys_arr_truncate"
            && matches!(self.chunk.consts.get(*none as usize), Some(Value::Null));
        found.then(|| kept.clone())
    }

    /// Is `fi` exactly `f(@a, v) { a = host.sys_arr_push(a, v) }`?
    fn is_push_method(&self, fi: usize) -> bool {
        let entry = self.chunk.functions[fi].entry as usize;
        let Some(
            [
                Op::LoadLocal(0),
                Op::LoadLocal(1),
                Op::CallHost(host, 2),
                Op::StoreLocal(0),
                Op::LoadConst(none),
                Op::Return,
                ..,
            ],
        ) = self.chunk.ops.get(entry..)
        else {
            return false;
        };
        let raw = self.interner.resolve(*host);
        raw.strip_prefix("host.").unwrap_or(raw) == "sys_arr_push"
            && matches!(self.chunk.consts.get(*none as usize), Some(Value::Null))
    }

    /// The local that gets the result of the op at `pc`.
    fn stored_next(&self, pc: usize) -> Option<u16> {
        match self.chunk.ops.get(pc + 1) {
            Some(Op::StoreLocal(d)) => Some(*d),
            _ => None,
        }
    }

    /// `sys_arr_push(arr, v)` on typed growable storage (`T *` + length + capacity).
    ///
    /// The array grows in place when the result goes straight back into the local that held it
    /// (`x = push(x, v)`), or when nothing else needs the old value. Other holders of the same
    /// buffer (`y = x`) have a length of their own and no spare capacity, so an element that
    /// lands behind their last one is not theirs; when a buffer gets too small, `sup_grow` moves
    /// only this holder to a larger one. Where elements hold memory themselves, all holders
    /// must agree on the length, so there the array first gets a buffer of its own.
    fn arr_push(&mut self, pc: usize, dest: Option<u16>, args: Vec<V>) -> Res<()> {
        let mut it = args.into_iter();
        let (Some(src), Some(val)) = (it.next(), it.next()) else {
            return self.err("push: abstract stack underflow");
        };
        let src = match Ty::grow_of(val.ty) {
            Some(rows) => self.with_rows(src, rows),
            None => src,
        };
        let val = self.as_row(val, src.ty);
        let target = match src.ty {
            Ty::ArrEmpty => Ty::grow_of(val.ty),
            t if t.is_arr() => Some(t),
            _ => None,
        };
        let Some(target) = target.filter(|t| t.elem() == Some(val.ty)) else {
            if val.ty == Ty::Top || !(src.ty == Ty::ArrEmpty || src.ty.is_arr()) {
                return self.err(format!("push of {:?} onto {:?}", val.ty, src.ty));
            }
            // From here on it is a list of anything.
            self.note_impure();
            let (to, new) = (self.part(&src)?, self.part(&val)?);
            let v = self.eager(Ty::Dyn, &format!("super_push({to}, {new})"));
            self.push(v);
            return Ok(());
        };
        let elem = self.elem_value(target, &val);
        let cty = target.cty();
        let cty = cty.trim_end();
        let esz = format!("sizeof({})", target.c_elem());
        let parts = self.parts(target);
        let full = |p: &str, n: &str, c: &str| match parts.as_str() {
            "NULL" => format!("{n} == {c}"),
            _ => format!("{n} == {c} || !sup_sole({p})"),
        };
        self.note_count();
        self.elems_change();
        // An `@` parameter may be what grows.
        self.writes_mem |= self.mut_param.contains(&true);
        let root = match src.ty {
            Ty::ArrEmpty => ALLOC_ROOT + pc as u32,
            _ if (ALLOC_ROOT..GLOBAL_ROOT).contains(&src.root) => src.root,
            // An array that grows is no longer the one that the caller passed.
            _ => UNKNOWN_ROOT,
        };

        let in_place = dest.filter(|&d| {
            let du = d as usize;
            let plain = if src.ty == Ty::ArrEmpty {
                true
            } else {
                let (p, n) = names(&format!("l{d}"), src.ty);
                src.a == p && src.b == n
            };
            plain
                && src.rmw == Some(d)
                && src.deps == [d]
                && du < self.nslots
                && self.st.locals[du] == src.ty
                && !self.mut_param.get(du).copied().unwrap_or(false)
        });

        if let Some(d) = in_place {
            self.materialize_dep(d);
            self.note_param_write(d);
            let (p, n, c) = self.declare_arr_vars(&format!("l{d}"), target);
            if src.ty == Ty::ArrEmpty {
                let filled = self.st.held.contains_key(&p);
                let code = self.put_code(&p, target, "nullptr", Some((&n, "0")), filled);
                self.line(&format!("{code} {c} = 0;"));
            }
            self.line(&format!(
                "if ({}) {p} = ({cty})sup_grow({p}, {n}, &{c}, {esz}, {parts});",
                full(&p, &n, &c)
            ));
            self.line(&format!("{p}[{n}] = {elem};"));
            self.line(&format!("{n} += 1;"));
            for v in [&p, &n, &c] {
                self.note_write_var(v);
            }
            self.st.held.insert(p.as_str(), target);
            self.note_slot_write(d, false);
            let du = d as usize;
            self.st.locals[du] = target;
            self.st.lcst[du] = None;
            self.st.llin[du] = None;
            self.st.lroot[du] = root;
            let mut v = V::arr(target, p, n, root);
            v.deps = vec![d];
            v.rmw = Some(d);
            self.push(v);
            return Ok(());
        }

        let base = self.fresh("t");
        let (np, nn) = self.declare_pair(&base, target);
        let nc = cap_name(&np);
        self.declare(&nc, "int64_t ", "0");
        self.assign(&nn, &src.b);
        if let Some(own) = self.take_owned(&src) {
            self.assign(&nc, if src.c.is_empty() { &src.b } else { &src.c });
            self.assign(&np, &own);
            self.line(&format!(
                "if ({}) {np} = ({cty})sup_grow({np}, {nn}, &{nc}, {esz}, {parts});",
                full(&np, &nn, &nc)
            ));
        } else {
            self.assign(&nc, "0");
            self.assign(
                &np,
                &format!(
                    "({cty})sup_push_copy({}, {nn}, &{nc}, {esz}, {parts})",
                    src.a
                ),
            );
        }
        self.give(&np, target);
        self.line(&format!("{np}[{nn}] = {elem};"));
        self.line(&format!("{nn} += 1;"));
        self.note_write_var(&nn);
        let mut v = V::arr(target, np, nn, root);
        v.c = nc;
        self.push(v);
        Ok(())
    }

    /// The first `kept` elements of `src`, where they are when the result goes back to the
    /// variable `dest` that held all of them.
    fn arr_cut(&mut self, pc: usize, dest: Option<u16>, src: &V, kept: &V) -> Res<()> {
        let param = src.root.checked_sub(1);
        if let Some(p) = param.filter(|p| self.is_mut_param_slot(*p as usize)) {
            return self.replace_list(p as usize);
        }
        let ty = src.ty;
        self.elems_change();
        self.note_store(src.root, None);
        let kept = self.conv(kept, Ty::I64)?;
        let kept = self.eager(Ty::I64, &kept).a;
        let kept = format!("({kept} < 0 ? 0LL : {kept} < {0} ? {kept} : {0})", src.b);
        let kept = self.eager(Ty::I64, &kept).a;
        let (esz, parts) = (format!("sizeof({})", ty.c_elem()), self.parts(ty));
        let own = dest.filter(|&d| {
            let du = d as usize;
            let (p, n) = names(&format!("l{d}"), ty);
            src.a == p
                && src.b == n
                && src.rmw == Some(d)
                && src.deps == [d]
                && self.st.locals[du] == ty
                && self.st.held.contains_key(&p)
                && !self.is_mut_param_slot(du)
        });
        if let Some(d) = own {
            self.note_count();
            self.materialize_dep(d);
            self.note_param_write(d);
            let (p, n, c) = self.declare_arr_vars(&format!("l{d}"), ty);
            self.line(&format!(
                "{p} = ({})sup_cut_list({p}, {n}, {kept}, &{c}, {esz}, {parts}); {n} = {kept};",
                ty.cty().trim_end()
            ));
            for v in [&p, &n, &c] {
                self.note_write_var(v);
            }
            self.note_slot_write(d, false);
            let du = d as usize;
            self.st.lcst[du] = None;
            self.st.llin[du] = None;
            self.st.lroot[du] = UNKNOWN_ROOT;
            let mut v = V::arr(ty, p, n, UNKNOWN_ROOT);
            v.deps = vec![d];
            v.rmw = Some(d);
            self.push(v);
            return Ok(());
        }
        if parts != "NULL" {
            // Every holder of a buffer with such elements counts all of them.
            let copy = dup_expr(self.plan, ty, &src.a, &kept);
            let v = self.eager_arr(ty, &copy, &kept, ALLOC_ROOT + pc as u32);
            self.push(v);
            return Ok(());
        }
        let mut out = src.clone();
        out.b = kept;
        out.c.clear();
        out.root = UNKNOWN_ROOT;
        // Length may shrink; drop constant-size knowledge.
        out.cst = None;
        self.push(out);
        Ok(())
    }

    // ----- host intrinsics --------------------------------------------------------------

    /// `or err` intrinsics: `__is_err(v)` tests the captured status, `__err_text(v)` reads the
    /// `fail` message (a plain string passes through, anything else is `""`, like the VM).
    fn err_probe(&mut self, name: &str, a: &V) -> Res<()> {
        if a.ty == Ty::Top && a.ferr.is_empty() {
            if name == "__is_err" {
                self.push(V::from_cst(Cst::B(false)));
                return Ok(());
            }
            return self.err(format!("{name} on a value-less result"));
        }
        if a.ty == Ty::Dyn {
            // A typed function that fails says so in `ferr`; a general one hands up an error value.
            let v = if name == "__is_err" {
                let boxed = format!("{}.tag == SUPER_TAG_ERR", a.a);
                let test = match a.ferr.is_empty() {
                    true => format!("({boxed})"),
                    false => format!("(({0} && {0} != sup_none_msg) || {boxed})", a.ferr),
                };
                let mut v = V::new(Ty::Bool, test);
                v.deps.clone_from(&a.deps);
                v
            } else if !a.ferr.is_empty() {
                let own = self.take(a);
                let said = self.hold_expr(Ty::Str, &format!("sup_err_text({})", a.ferr));
                let both = format!("({} ? {said} : sup_err_text_boxed({own}))", a.ferr);
                self.eager(Ty::Str, &both)
            } else {
                let own = self.take(a);
                self.eager(Ty::Str, &format!("sup_err_text_boxed({own})"))
            };
            self.push(v);
            return Ok(());
        }
        let fallible = !a.ferr.is_empty();
        if name == "__is_err" {
            if fallible && a.fnone {
                // Where there is no error it may still be `none`.
                let a = self.settle_status(a)?;
                return self.err_probe(name, &a);
            }
            let v = if fallible {
                V::new(Ty::Bool, format!("({} != nullptr)", a.ferr))
            } else {
                let mut c = V::from_cst(Cst::B(false));
                c.probe = true;
                c
            };
            self.push(v);
            return Ok(());
        }
        let v = if fallible {
            let status = V::new(Ty::Str, a.ferr.clone());
            self.lend(Ty::Str, &format!("sup_err_text({})", a.ferr), &[&status])
        } else if a.ty == Ty::Str {
            let mut s = a.clone();
            s.ferr.clear();
            s
        } else {
            V::new(Ty::Str, "SUP_LIT(\"\")")
        };
        self.push(v);
        Ok(())
    }

    /// A type that is known here needs no test; a boxed value is tested and then unboxed.
    fn hold(&mut self, held: Held, absent: bool) -> Res<()> {
        let a = self.pop_or_none()?;
        if let (Ty::Opt(part), true) = (a.ty, absent) {
            let fits = match (part, held) {
                (Part::I64, Held::Int) | (Part::F64, Held::Float) => true,
                (Part::Bool, Held::Bool) | (Part::Str, Held::Str) => true,
                (Part::Struct(id), Held::Named(name)) => {
                    let label = &self.plan.structs[id as usize].label;
                    label.as_deref() == Some(self.interner.resolve(name))
                }
                _ => false,
            };
            if fits {
                self.push(a);
                return Ok(());
            }
        }
        let a = self.whole(a)?;
        let want = match held {
            Held::Int => Ty::I64,
            Held::Float => Ty::F64,
            Held::Num(num) => computed(num),
            Held::Bool => Ty::Bool,
            Held::Str => Ty::Str,
            Held::Named(_) => Ty::Dyn,
        };
        let v = match (a.ty, held) {
            (Ty::Bot, _) => a,
            (Ty::Dyn, _) => {
                let test = |v: &str| hold_call(v, held, absent, self.interner);
                match held {
                    // The same value, so its hold moves along.
                    Held::Named(_) | Held::Str if absent || want == Ty::Dyn => {
                        let own = self.take(&a);
                        let call = hold_call(&own, held, absent, self.interner);
                        self.eager(Ty::Dyn, &call)
                    }
                    Held::Int | Held::Float | Held::Num(_) | Held::Bool if absent => {
                        let call = format!("super_clone({})", test(&a.a));
                        self.note_count();
                        self.eager(Ty::Dyn, &call)
                    }
                    Held::Int => self.eager(want, &format!("{}.as.i", test(&a.a))),
                    Held::Float | Held::Num(Num::F32) => {
                        self.eager(want, &format!("{}.as.f", test(&a.a)))
                    }
                    Held::Num(_) => self.eager(want, &format!("{}.as.i", test(&a.a))),
                    Held::Bool => self.eager(want, &format!("{}.as.b", test(&a.a))),
                    Held::Str | Held::Named(_) => {
                        let own = self.take(&a);
                        let call = hold_call(&own, held, absent, self.interner);
                        self.eager(want, &format!("{call}.as.s"))
                    }
                }
            }
            (Ty::Struct(id), Held::Named(name))
                if self.plan.structs[id as usize].label.as_deref()
                    == Some(self.interner.resolve(name)) =>
            {
                a
            }
            (Ty::I64, Held::Float) => {
                self.push(a);
                return self.to_float();
            }
            (Ty::I64, Held::Num(num)) if num != Num::F32 => match a.cst {
                Some(Cst::I(n)) if num.has(n) => a,
                _ => self.eager(Ty::I64, &stored(num, &a.a)),
            },
            (Ty::I64 | Ty::F64, Held::Num(Num::F32)) => {
                let x = self.conv(&a, Ty::F64)?;
                self.eager(Ty::F64, &format!("(double)(float)({x})"))
            }
            (t, _) if t == want => a,
            // Behind a test of a value that is still unknown, this may be a branch not taken.
            _ if self.saw_bot => V::bot(),
            (Ty::Top, _) => return self.err(format!("unknown value where {held:?} is declared")),
            // The program stops here, if it ever comes here.
            _ => {
                let other = self.part(&a)?;
                let other = self.eager(Ty::Dyn, &other);
                self.push(other);
                return self.hold(held, absent);
            }
        };
        self.push(v);
        Ok(())
    }

    /// The list `v` as one of the class `to`, which stores its numbers in another width. `None`
    /// if these are not two such classes.
    fn restore(&mut self, v: &V, to: Ty, name: &str) -> Res<Option<V>> {
        if v.ty == Ty::ArrEmpty {
            // The first element decides about `[]`, unless the place does.
            return Ok(match to {
                Ty::ArrN(_) | Ty::ArrRows(_) => {
                    Some(self.eager_arr(to, "nullptr", "0", UNKNOWN_ROOT))
                }
                _ => None,
            });
        }
        if matches!(v.ty, Ty::Bytes(_)) && to == BYTES {
            let mut list = v.clone();
            list.ty = BYTES;
            return Ok(Some(list));
        }
        let numbers = |ty: Ty| ty.elem().filter(|e| matches!(e, Ty::I64 | Ty::F64));
        let (Some(from), Some(elem)) = (numbers(v.ty), numbers(to)) else {
            return Ok(None);
        };
        if from == Ty::F64 && elem == Ty::I64 {
            return Ok(None);
        }
        self.note_count();
        let n = self.eager(Ty::I64, &v.b);
        let room = format!("sup_room({}, sizeof({}))", n.a, to.c_elem());
        let room = format!("({}){room}", to.cty().trim_end());
        let made = self.eager_arr(to, &room, &n.a, UNKNOWN_ROOT);
        let k = self.fresh("k");
        let e = format!("({}){}[{k}]", elem.cty().trim_end(), v.a);
        let e = match to {
            Ty::ArrN(num) if num != Num::F32 => {
                format!("sup_part_{}({e}, \"{}\")", num.name(), escape(name))
            }
            Ty::ArrN(num) => stored(num, &e),
            _ => e,
        };
        self.line(&format!(
            "for (int64_t {k} = 0; {k} < {}; ++{k}) {}[{k}] = {e};",
            made.b, made.a
        ));
        Ok(Some(made))
    }

    /// The list of whole numbers `v` as bytes, of each number the lowest one.
    fn low_bytes(&mut self, v: &V) -> V {
        if v.ty.is_bytes() {
            return v.clone();
        }
        self.note_count();
        let n = self.eager(Ty::I64, &v.b).a;
        self.eager_arr(
            BYTES,
            &format!("sup_low_bytes({}, {n})", v.a),
            &n,
            UNKNOWN_ROOT,
        )
    }

    /// Lists of fewer bits for parameters that are not declared as such: a function that changes
    /// or keeps its copy may store any number there. A variable that is lent becomes a list of
    /// 64-bit numbers itself if a test after the call stores it as declared again.
    fn widen_args(&mut self, pc: usize, fi: usize, args: &mut [V], back: &[(u16, u16)]) -> Res<()> {
        let arity = args.len();
        for (p, arg) in args.iter_mut().enumerate() {
            let p = p as u16;
            let called = &self.chunk.functions[fi];
            let lent = back.iter().find(|(_, param)| *param == p);
            if lent.is_some_and(|(slot, _)| !self.tested_after(pc, *slot)) {
                let says = matches!(called.param_tags.get(p as usize), Some(CTag::ArrNum(_)))
                    || called.row_params.contains(&p);
                let narrow = matches!(arg.ty, Ty::ArrN(_) | Ty::ArrRows(_));
                if self.open_store && narrow && !says && arity > 1 {
                    return self.err("a number of any size for a list of fewer bits");
                }
                continue;
            }
            let takes = || self.plan.owners.is_none_or(|o| o.takes(fi, p));
            let num = match arg.ty {
                Ty::ArrRows(_)
                    if !called.row_params.contains(&p) && (lent.is_some() || takes()) =>
                {
                    return self
                        .err("rows of numbers of fewer bits for a parameter without a type");
                }
                Ty::ArrN(num) => num,
                _ => continue,
            };
            if lent.is_some() && only_lends(self.chunk, self.interner, fi, p, num, 8) {
                continue;
            }
            let declared = matches!(called.param_tags.get(p as usize), Some(CTag::ArrNum(_)));
            if declared || (lent.is_none() && !takes()) {
                continue;
            }
            let wide = Ty::arr_of(computed(num)).ok_or("a list of numbers")?;
            let Some(stored) = self.restore(arg, wide, "")? else {
                continue;
            };
            *arg = match lent {
                Some((slot, _)) => {
                    self.store_local(*slot, stored)?;
                    self.load_local(*slot)?
                }
                None => stored,
            };
        }
        Ok(())
    }

    /// The call changed `lent`, a copy of the list in variable `slot` that stores its numbers in
    /// another width. The variable gets them back.
    fn hand_back(&mut self, slot: u16, lent: &V) -> Res<()> {
        let to = self.st.locals[slot as usize];
        if to == Ty::Bot {
            return Ok(());
        }
        if !self.is_mut_param_slot(slot as usize) {
            if matches!(to, Ty::Bytes(_)) {
                // The parameter made a list of the bytes, and that is what the variable is now.
                return self.store_local(slot, lent.clone());
            }
            let back = self.restore(lent, to, "")?;
            return self.store_local(slot, back.ok_or("a list of another kind lent with `@`")?);
        }
        let numbers = |ty: Ty| ty.elem().filter(|e| matches!(e, Ty::I64 | Ty::F64));
        let (Some(from), Some(elem)) = (numbers(lent.ty), numbers(to)) else {
            return self.err("a list of another kind lent with `@`");
        };
        if from != elem || to.narrow().is_some() {
            return self.err("a list of another kind lent with `@`");
        }
        // The caller sees what is written into its own list, which is as long as the copy.
        self.elems_change();
        self.note_store(self.st.lroot[slot as usize], None);
        let (list, _) = names(&format!("l{slot}"), to);
        let k = self.fresh("k");
        self.line(&format!(
            "for (int64_t {k} = 0; {k} < {}; ++{k}) {list}[{k}] = ({}){}[{k}];",
            lent.b,
            elem.cty().trim_end(),
            lent.a
        ));
        Ok(())
    }

    /// Is the variable `slot`, which the call at `pc` changes, tested right after it?
    fn tested_after(&self, pc: usize, slot: u16) -> bool {
        let tests = self.chunk.ops[pc + 1..]
            .as_chunks::<5>()
            .0
            .iter()
            .map_while(|ops| {
                let [
                    Op::LoadLocal(from),
                    Op::LoadConst(_),
                    Op::LoadConst(_),
                    test,
                    Op::StoreLocal(to),
                ] = ops
                else {
                    return None;
                };
                let fits = matches!(test, Op::CallHost(name, 3)
                if self.interner.resolve(*name) == "__fits");
                (fits && from == to).then_some(*to)
            });
        tests.into_iter().any(|tested| tested == slot)
    }

    fn to_float(&mut self) -> Res<()> {
        let a = self.pop()?;
        match (a.ty, a.cst) {
            (_, Some(Cst::I(n))) => self.push(V::from_cst(Cst::F(n as f64))),
            (Ty::I64, _) => {
                let mut v = V::new(Ty::F64, self.conv(&a, Ty::F64)?);
                v.deps = a.deps.clone();
                self.push(v);
            }
            (Ty::Dyn, _) => {
                let v = self.eager(Ty::Dyn, &format!("super_to_float({})", a.a));
                self.push(v);
            }
            _ => self.push(a),
        }
        Ok(())
    }

    /// Is every value of class `ty` known to have the shape (see `shapes.rs`)?
    fn has_shape(&self, ty: Ty, shape: &str) -> bool {
        let shape = shape.trim_start_matches('?');
        let inner = shape.get(1..).unwrap_or_default();
        match (shape.chars().next(), ty) {
            (_, Ty::Dyn | Ty::Top) => false,
            (Some('*') | None, _) | (Some('['), Ty::ArrEmpty) => true,
            (Some('i'), Ty::I64)
            | (Some('f'), Ty::F64)
            | (Some('b'), Ty::Bool)
            | (Some('s'), Ty::Str) => true,
            (Some('n'), Ty::Struct(id)) => {
                self.plan.structs[id as usize].label.as_deref() == Some(inner)
            }
            (Some('['), Ty::Range) => self.has_shape(Ty::I64, inner),
            // Bytes become a list where the type names its numbers.
            (Some('['), Ty::Bytes(_)) => inner.starts_with('*'),
            (Some('['), Ty::ArrN(num)) => inner.starts_with(num.sign()) || inner.starts_with('*'),
            (Some('['), Ty::ArrI64 | Ty::ArrF64)
                if inner.starts_with(|c| Num::of_sign(c).is_some()) =>
            {
                false
            }
            (Some('['), ty) => ty.elem().is_some_and(|item| self.has_shape(item, inner)),
            _ => false,
        }
    }

    /// Push `value` as a place with this declared shape keeps it.
    fn fit_known(&mut self, value: &V, shape: &str, name: &str) -> Res<()> {
        if self.has_shape(value.ty, shape) && value.ty != Ty::ArrEmpty {
            self.push(value.clone());
            return Ok(());
        }
        let inner = shape.trim_start_matches('?');
        let held = match inner.chars().next() {
            Some('i') => Some(Held::Int),
            Some('f') => Some(Held::Float),
            Some('b') => Some(Held::Bool),
            Some('s') => Some(Held::Str),
            Some('n') => self.interner.lookup(&inner[1..]).map(Held::Named),
            sign => sign.and_then(Num::of_sign).map(Held::Num),
        };
        if let Some(held) = held {
            self.push(value.clone());
            return self.hold(held, inner.len() < shape.len());
        }
        if let Some(to) = shape_class(shape)
            && let Some(stored) = self.restore(value, to, name)?
        {
            self.push(stored);
            return Ok(());
        }
        if value.ty == Ty::ArrEmpty {
            self.push(value.clone());
            return Ok(());
        }
        self.note_impure();
        let boxed = self.box_given(value)?;
        let texts = [shape, name].map(escape);
        let e = format!("super_fits({boxed}, \"{}\", \"{}\")", texts[0], texts[1]);
        let v = self.eager(Ty::Dyn, &e);
        self.push(v);
        Ok(())
    }

    fn host_call(&mut self, pc: usize, sym: super_core::SymId, arity: usize) -> Res<()> {
        let args = self.pop_args(arity)?;
        if args.iter().any(|a| a.ty == Ty::Bot) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        let raw = self.interner.resolve(sym).to_string();
        let bare = crate::traits::bare_name(&raw).to_string();
        let f1 = |n: &str| -> Option<&'static str> {
            Some(match n {
                "sys_sqrt" => "sqrt",
                "sys_floor" => "floor",
                "sys_ceil" => "ceil",
                "sys_round" => "round",
                "sys_sin" => "sin",
                "sys_cos" => "cos",
                "sys_tan" => "tan",
                "sys_asin" => "asin",
                "sys_acos" => "acos",
                "sys_atan" => "atan",
                "sys_exp" => "exp",
                "sys_ln" | "sys_log" => "log",
                "sys_log2" => "log2",
                "sys_log10" => "log10",
                "sys_cbrt" => "cbrt",
                "sys_sinh" => "sinh",
                "sys_cosh" => "cosh",
                _ => return None,
            })
        };
        let f2 = |n: &str| -> Option<&'static str> {
            Some(match n {
                "sys_atan2" => "atan2",
                "sys_pow" => "pow",
                "sys_fmod" => "sup_fmod",
                "sys_hypot" => "hypot",
                _ => return None,
            })
        };
        if arity == 1
            && let Some(cf) = f1(&bare)
        {
            let x = self.conv(&args[0], Ty::F64)?;
            let mut v = V::new(Ty::F64, format!("{cf}({x})"));
            v.deps = args[0].deps.clone();
            self.push(v);
            return Ok(());
        }
        if arity == 2
            && let Some(cf) = f2(&bare)
        {
            let x = self.conv(&args[0], Ty::F64)?;
            let y = self.conv(&args[1], Ty::F64)?;
            let mut v = V::new(Ty::F64, format!("{cf}({x}, {y})"));
            v.deps = merge_deps(&args[0].deps, &args[1].deps);
            self.push(v);
            return Ok(());
        }
        if arity == 1 && matches!(bare.as_str(), "__is_err" | "__err_text") {
            return self.err_probe(&bare, &args[0]);
        }
        if let ("__uncaught", [why]) = (bare.as_str(), args.as_slice()) {
            self.note_impure();
            self.line(&format!("sup_stop(\"\", {});", why.a));
            self.live = false;
            return Ok(());
        }
        if bare == "__fits"
            && let [value, shape, name] = args.as_slice()
            && let Some(shape) = shape.sconst
            && let Value::Str(shape) = &self.chunk.consts[shape as usize]
            && let Some(name) = name.sconst
            && let Value::Str(name) = &self.chunk.consts[name as usize]
        {
            let known = shape.starts_with('=');
            let shape = shape.trim_start_matches('=');
            if self.has_shape(value.ty, shape) && value.ty != Ty::ArrEmpty {
                self.push(value.clone());
                return Ok(());
            }
            if let Some(to) = shape_class(shape)
                && let Some(stored) = self.restore(value, to, name)?
            {
                self.push(stored);
                return Ok(());
            }
            if known || value.ty == Ty::ArrEmpty {
                self.push(value.clone());
                return Ok(());
            }
        }
        // What holds the field is known here, so its type says what fits.
        if bare == "__held_in"
            && let [value, holder, all] = args.as_slice()
            && let Some(all) = all.sconst
            && let Value::Str(all) = &self.chunk.consts[all as usize]
            && !matches!(holder.ty, Ty::Dyn | Ty::Top)
        {
            let label = match holder.ty {
                Ty::Struct(id) => self.plan.structs[id as usize].label.clone(),
                _ => None,
            };
            let declared =
                label.map_or(Ok(None), |label| crate::shapes::declared(&label, None, all));
            let Ok(declared) = declared else {
                return self.err("a field that the type does not declare");
            };
            let Some((shape, name)) = declared else {
                self.push(value.clone());
                return Ok(());
            };
            let (shape, name) = (shape.to_owned(), name.to_owned());
            return self.fit_known(value, &shape, &name);
        }
        if bare == "__is_a"
            && let [recv, owner] = args.as_slice()
            && let Some(name) = owner.sconst
            && let Value::Str(name) = &self.chunk.consts[name as usize]
            && !matches!(recv.ty, Ty::Dyn | Ty::Top)
        {
            // The shape is known, so the branch on it folds and the direct call remains.
            let is_a = match recv.ty {
                Ty::Struct(id) => match self.plan.structs[id as usize].label.as_deref() {
                    Some(label) => label == name.as_str(),
                    None => name.as_str() == "__Map",
                },
                t => name.as_str() == "__Array" && (t.is_arr() || t == Ty::ArrEmpty),
            };
            let mut v = V::from_cst(Cst::B(is_a));
            v.probe = true;
            self.push(v);
            return Ok(());
        }
        if bare == "__of_type"
            && let [value, types] = args.as_slice()
            && let Some(names) = types.sconst
            && let Value::Str(names) = &self.chunk.consts[names as usize]
            && !matches!(value.ty, Ty::Top | Ty::Bot)
        {
            if value.ty == Ty::Dyn {
                let names = super::escape_c_string(names);
                let test = format!("super_type_among({}, \"{names}\")", value.a);
                let v = self.eager(Ty::Bool, &test);
                self.push(v);
                return Ok(());
            }
            let label = match value.ty {
                Ty::Struct(id) => self.plan.structs[id as usize].label.as_deref(),
                _ => None,
            };
            let is_one = |label| names.split('|').any(|name| name == label);
            let mut v = V::from_cst(Cst::B(label.is_some_and(is_one)));
            v.probe = true;
            self.push(v);
            return Ok(());
        }
        if bare == "__bare"
            && let [a] = args.as_slice()
            && !matches!(a.ty, Ty::Dyn | Ty::Top)
        {
            let named = match a.ty {
                Ty::Struct(id) => {
                    let def = &self.plan.structs[id as usize];
                    def.label.is_some() && def.function.is_none()
                }
                _ => false,
            };
            let mut v = V::from_cst(Cst::B(!named));
            v.probe = true;
            self.push(v);
            return Ok(());
        }
        if bare == "__plain" {
            let holds_parts = |a: &V| a.ty.is_struct() || a.ty.is_arr() || a.ty == Ty::ArrEmpty;
            let scalar = |a: &V| a.ty.is_scalar() || a.ty == Ty::Str;
            let known = if args.iter().any(holds_parts) {
                Some(false)
            } else {
                args.iter().all(scalar).then_some(true)
            };
            if let Some(plain) = known {
                let mut v = V::from_cst(Cst::B(plain));
                v.probe = true;
                self.push(v);
                return Ok(());
            }
        }
        let is_push = bare == "sys_arr_push" && arity == 2;
        let is_len = matches!(
            bare.as_str(),
            "sys_arr_len" | "len" | "__len" | "__field_len"
        ) && arity == 1;
        if !is_push && !is_len && args.iter().any(|a| a.ty == Ty::ArrEmpty) {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        }
        // The type is known here, so nothing is left to test.
        let number = |a: &V| matches!(a.ty, Ty::I64 | Ty::F64 | Ty::Bool);
        let bare = match (bare.as_str(), args.as_slice()) {
            ("__field_len", [a]) if a.ty.is_arr() || matches!(a.ty, Ty::Str | Ty::ArrEmpty) => {
                "__len"
            }
            ("__to_int", [a]) if number(a) => "sys_to_int",
            ("__to_float", [a]) if number(a) => "sys_to_float",
            (bare, _) => bare,
        };
        match (bare, arity) {
            ("sys_abs" | "abs" | "__abs", 1) => {
                let a = &args[0];
                let mut v = match a.ty {
                    Ty::F64 => V::new(Ty::F64, format!("fabs({})", a.a)),
                    Ty::I64 | Ty::Bool if bare == "sys_abs" => {
                        V::new(Ty::F64, format!("fabs({})", self.conv(a, Ty::F64)?))
                    }
                    Ty::I64 | Ty::Bool => {
                        V::new(Ty::I64, format!("sup_iabs({})", self.conv(a, Ty::I64)?))
                    }
                    _ if bare == "sys_abs" => {
                        let (a, arr) = (self.general(a)?.a, self.fresh("hargs"));
                        self.line(&format!("SuperVal {arr}[1] = {{ {a} }};"));
                        self.eager(Ty::Dyn, &super::host_call(&raw, &arr, 1))
                    }
                    t => return self.err(format!("abs of {t:?}")),
                };
                v.deps = a.deps.clone();
                self.push(v);
            }
            ("sys_to_int", 1) => {
                let a = &args[0];
                let mut v = match a.ty {
                    Ty::I64 => V::new(Ty::I64, a.a.clone()),
                    Ty::F64 | Ty::Bool => V::new(Ty::I64, self.conv(a, Ty::I64)?),
                    Ty::Dyn => self.eager(Ty::I64, &format!("super_as_i({})", a.a)),
                    _ => {
                        let a = self.general(a)?;
                        self.eager(Ty::I64, &format!("super_as_i({})", a.a))
                    }
                };
                v.deps = a.deps.clone();
                v.lin = lin_of(a);
                v.cst = a.cst.map(|c| Cst::I(c.as_i()));
                self.push(v);
            }
            ("sys_to_float", 1) => {
                let mut a = args[0].clone();
                if !a.ty.is_scalar() {
                    a = self.general(&a)?;
                }
                let mut v = V::new(Ty::F64, self.conv(&a, Ty::F64)?);
                v.deps = a.deps.clone();
                self.push(v);
            }
            ("sys_arr_len" | "len" | "__len", 1) => {
                let a = &args[0];
                if a.ty == Ty::ArrEmpty {
                    self.push(V::from_cst(Cst::I(0)));
                } else if a.ty.is_arr() {
                    let mut v = V::new(Ty::I64, a.b.clone());
                    v.deps = a.deps.clone();
                    self.push(v);
                } else if a.ty == Ty::Str {
                    let e = format!("sup_byte_len({})", a.a);
                    let v = self.eager(Ty::I64, &e);
                    self.push(v);
                } else if a.ty == Ty::Range {
                    let e = format!("({1} > {0} ? {1} - {0} : 0)", a.a, a.b);
                    let v = self.eager(Ty::I64, &e);
                    self.push(v);
                } else if a.ty != Ty::Bot && a.ty != Ty::Top {
                    let a = self.general(a)?;
                    let v = self.eager(Ty::I64, &format!("super_len({})", a.a));
                    self.push(v);
                } else {
                    return self.err(format!("len of {:?}", a.ty));
                }
            }
            ("sys_json_encode" | "sys_json_body", 1)
                if match args[0].ty {
                    Ty::Struct(id) | Ty::ArrStruct(id) => self.plan.boxable(id),
                    t => t.is_iter_arr(),
                } =>
            {
                let base = self.fresh("j");
                let write = json_write(args[0].ty, &args[0].a, &args[0].b);
                let write = write.replacen("(b, ", &format!("(&{base}, "), 1);
                self.line(&format!("SupBuf {base} = {{0}}; {write};"));
                let v = self.eager(Ty::Str, &format!("sup_buf_text(&{base})"));
                self.push(v);
            }
            ("sys_str_len", 1) if args[0].ty == Ty::Str => {
                let e = format!("sup_str_len({})", args[0].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_str_find", 3) if args[0].ty == Ty::Str && args[1].ty == Ty::Str => {
                let from = self.conv(&args[2], Ty::I64)?;
                let e = format!("sup_str_find({}, {}, {from})", args[0].a, args[1].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_str_match_at", 3) if args[0].ty == Ty::Str && args[1].ty == Ty::Str => {
                let at = self.conv(&args[2], Ty::I64)?;
                let e = format!("sup_str_match_at({}, {}, {at})", args[0].a, args[1].a);
                let v = self.eager(Ty::Bool, &e);
                self.push(v);
            }
            ("sys_ord", 1) if args[0].ty == Ty::Str => {
                let e = format!("sup_ord({})", args[0].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_byte_at", 2) if args[0].ty == Ty::Str => {
                let i = self.conv(&args[1], Ty::I64)?;
                let e = format!("sup_byte_at({}, {i})", args[0].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_byte_len", 1) if args[0].ty == Ty::Str => {
                let e = format!("sup_byte_len({})", args[0].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_str_to_bytes", 1) if args[0].ty == Ty::Str => {
                let n = self.eager(Ty::I64, &format!("sup_byte_len({})", args[0].a));
                let arr = self.alloc_array(pc, Ty::ArrI64, None, &n.a, false)?;
                self.line(&format!("sup_str_lanes({}, {});", arr.a, args[0].a));
                self.push(arr);
            }
            ("sys_byte_slice", 3) if args[0].ty == Ty::Str => {
                let lo = self.conv(&args[1], Ty::I64)?;
                let hi = self.conv(&args[2], Ty::I64)?;
                let e = format!("sup_byte_slice({}, {lo}, {hi})", args[0].a);
                let v = self.eager(Ty::Str, &e);
                self.push(v);
            }
            ("sys_byte_find", 3) if args[0].ty == Ty::Str && args[1].ty == Ty::Str => {
                let from = self.conv(&args[2], Ty::I64)?;
                let e = format!("sup_byte_find({}, {}, {from})", args[0].a, args[1].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_byte_find_limit", 4) if args[0].ty == Ty::Str && args[1].ty == Ty::Str => {
                let from = self.conv(&args[2], Ty::I64)?;
                let limit = self.conv(&args[3], Ty::I64)?;
                let e = format!(
                    "sup_byte_find_limit({}, {}, {from}, {limit})",
                    args[0].a, args[1].a
                );
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_byte_match_at", 3) if args[0].ty == Ty::Str && args[1].ty == Ty::Str => {
                let at = self.conv(&args[2], Ty::I64)?;
                let e = format!("sup_byte_match_at({}, {}, {at})", args[0].a, args[1].a);
                let v = self.eager(Ty::Bool, &e);
                self.push(v);
            }
            ("sys_byte_eq_range", 4) if args[0].ty == Ty::Str && args[3].ty == Ty::Str => {
                let lo = self.conv(&args[1], Ty::I64)?;
                let hi = self.conv(&args[2], Ty::I64)?;
                let e = format!(
                    "sup_byte_eq_range({}, {lo}, {hi}, {})",
                    args[0].a, args[3].a
                );
                let v = self.eager(Ty::Bool, &e);
                self.push(v);
            }
            ("sys_byte_eq_ranges", 6) if args[0].ty == Ty::Str && args[3].ty == Ty::Str => {
                let alo = self.conv(&args[1], Ty::I64)?;
                let ahi = self.conv(&args[2], Ty::I64)?;
                let blo = self.conv(&args[4], Ty::I64)?;
                let bhi = self.conv(&args[5], Ty::I64)?;
                let e = format!(
                    "sup_byte_eq_ranges({}, {alo}, {ahi}, {}, {blo}, {bhi})",
                    args[0].a, args[3].a
                );
                let v = self.eager(Ty::Bool, &e);
                self.push(v);
            }
            ("sys_chr", 1) => {
                let x = self.conv(&args[0], Ty::I64)?;
                // Lazy: `out + chr(c)` uses `chr_code` → `sup_sapp_ascii` with no 1-char temp.
                // Materialize `sup_chr(...)` only if the string value is actually read.
                let mut v = V::new(Ty::Str, format!("sup_chr({x})"));
                v.deps = args[0].deps.clone();
                v.chr_code = Some(x);
                self.push(v);
            }
            ("sys_str_push_ascii", 2) if args[0].ty == Ty::Str => {
                let code = self.conv(&args[1], Ty::I64)?;
                if let Some(s) = args[0].app {
                    self.append(s, "ascii", &format!("({code}) & 255"));
                } else {
                    let e = format!("sup_push_ascii({}, {code})", args[0].a);
                    let v = self.eager(Ty::Str, &e);
                    self.push(v);
                }
            }
            ("sys_str_push_i64", 2) if args[0].ty == Ty::Str => {
                let iv = self.conv(&args[1], Ty::I64)?;
                if let Some(s) = args[0].app {
                    self.append(s, "i", &iv);
                } else {
                    let e = format!("sup_push_i64({}, {iv})", args[0].a);
                    let v = self.eager(Ty::Str, &e);
                    self.push(v);
                }
            }
            ("sys_sb_new", 1) => {
                let cap = self.conv(&args[0], Ty::I64)?;
                let v = self.eager(Ty::I64, &format!("sup_sb_new({cap})"));
                self.push(v);
            }
            ("sys_sb_stack", 1) => {
                let cap = self.conv(&args[0], Ty::I64)?;
                let v = self.eager(Ty::I64, &format!("sup_sb_stack({cap})"));
                self.push(v);
            }
            ("sys_sb_lit", 2) if args[1].ty == Ty::Str => {
                let h = self.conv(&args[0], Ty::I64)?;
                // Const strings → length-known litn (peer Buf.lit / no strlen).
                if let Some(s) = self.const_str(&args[1]) {
                    let n = s.len();
                    self.line(&format!("sup_sb_litn({h}, {}, {n}ULL);", args[1].a));
                } else {
                    self.line(&format!("sup_sb_lit({h}, {});", args[1].a));
                }
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_litn", 3) if args[1].ty == Ty::Str => {
                let h = self.conv(&args[0], Ty::I64)?;
                let n = self.conv(&args[2], Ty::I64)?;
                self.line(&format!(
                    "sup_sb_litn({h}, {t}, strnlen({t}, (size_t){n}));",
                    t = args[1].a
                ));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_ascii", 2) => {
                let h = self.conv(&args[0], Ty::I64)?;
                let code = self.conv(&args[1], Ty::I64)?;
                self.line(&format!("sup_sb_ascii({h}, {code});"));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_i64", 2) => {
                let h = self.conv(&args[0], Ty::I64)?;
                let iv = self.conv(&args[1], Ty::I64)?;
                self.line(&format!("sup_sb_i64({h}, {iv});"));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_set", 3) => {
                let h = self.conv(&args[0], Ty::I64)?;
                let i = self.conv(&args[1], Ty::I64)?;
                let code = self.conv(&args[2], Ty::I64)?;
                self.line(&format!("sup_sb_set({h}, {i}, {code});"));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_len", 1) => {
                let h = self.conv(&args[0], Ty::I64)?;
                let v = self.eager(Ty::I64, &format!("sup_sb_len({h})"));
                self.push(v);
            }
            ("sys_sb_clear", 1) => {
                let h = self.conv(&args[0], Ty::I64)?;
                self.line(&format!("sup_sb_clear({h});"));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_free", 1) => {
                let h = self.conv(&args[0], Ty::I64)?;
                self.line(&format!("sup_sb_free({h});"));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_cat", 2) => {
                let d = self.conv(&args[0], Ty::I64)?;
                let s = self.conv(&args[1], Ty::I64)?;
                self.line(&format!("sup_sb_cat({d}, {s});"));
                self.note_impure();
                self.push(V::unit());
            }
            ("sys_sb_cstr", 1) => {
                let h = self.conv(&args[0], Ty::I64)?;
                let v = self.eager(Ty::Str, &format!("sup_sb_cstr({h})"));
                self.push(v);
            }
            ("sys_sb_finish", 1) => {
                let h = self.conv(&args[0], Ty::I64)?;
                let v = self.eager(Ty::Str, &format!("sup_sb_finish({h})"));
                self.push(v);
            }
            ("sys_heap_raise", 1) => {
                let most = self.conv(&args[0], Ty::I64)?;
                let v = self.eager(Ty::I64, &format!("sup_heap_raise({most})"));
                self.note_impure();
                self.push(v);
            }
            ("sys_limit_over", 3) => {
                let mut of = Vec::with_capacity(3);
                for arg in &args[..3] {
                    of.push(self.conv(arg, Ty::I64)?);
                }
                let v = self.eager(Ty::I64, &format!("sup_heap_over({})", of.join(", ")));
                self.note_impure();
                self.push(v);
            }
            (
                "sys_heap_live" | "sys_heap_peak" | "sys_heap_mark" | "sys_limit_most"
                | "sys_limit_from",
                0,
            ) => {
                let of = match bare {
                    "sys_heap_live" => "sup_heap_now()",
                    "sys_heap_peak" | "sys_limit_most" => "sup_heap_most()",
                    _ => "sup_heap_mark()",
                };
                let v = self.eager(Ty::I64, of);
                self.note_impure();
                self.push(v);
            }
            ("sys_mono_ns", 0) => {
                let v = self.eager(Ty::I64, "sup_mono_ns()");
                self.note_impure();
                self.push(v);
            }
            ("__slice", 3)
                if args[0].ty == Ty::Str && args[1..].iter().all(|a| a.ty == Ty::I64) =>
            {
                let (lo, hi) = (self.idx_expr(&args[1])?, self.idx_expr(&args[2])?);
                let e = format!("sup_str_slice({}, {lo}, {hi})", args[0].a);
                let v = self.eager(Ty::Str, &e);
                self.push(v);
            }
            // `xs[lo..hi]` copies the clamped range.
            ("__slice", 3)
                if matches!(args[0].ty, Ty::ArrI64 | Ty::ArrF64 | Ty::ArrStr)
                    && args[1..].iter().all(|a| a.ty == Ty::I64) =>
            {
                let (lo, hi) = (self.idx_expr(&args[1])?, self.idx_expr(&args[2])?);
                let src = &args[0];
                let n = self.eager(Ty::I64, &src.b);
                let clamp = |e: &str| {
                    let n = &n.a;
                    format!("(({e}) < 0 ? 0LL : ({e}) < {n} ? ({e}) : {n})")
                };
                let l = self.eager(Ty::I64, &clamp(&lo));
                let h = self.eager(Ty::I64, &clamp(&hi));
                let len = self.eager(
                    Ty::I64,
                    &format!("({} > {} ? {} - {} : 0LL)", h.a, l.a, h.a, l.a),
                );
                let out = self.alloc_array(pc, args[0].ty, None, &len.a, false)?;
                let cty = args[0].ty.elem().ok_or("slice of non-array")?.cty();
                self.line(&format!(
                    "if ({len} > 0) memcpy({dst}, {src} + {l}, (size_t){len} * sizeof({cty}));",
                    len = len.a,
                    dst = out.a,
                    src = src.a,
                    l = l.a,
                    cty = cty.trim_end()
                ));
                let parts = self.parts(args[0].ty);
                if parts != "NULL" {
                    self.line(&format!("{parts}({}, {}, 1);", out.a, len.a));
                }
                self.push(out);
            }
            ("sys_crc32", 1) if args[0].ty == Ty::Str => {
                let e = format!("sup_crc32_str({})", args[0].a);
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_crc32_bytes_range", 3)
                if args[0].ty == Ty::ArrI64 && args[1].ty == Ty::I64 && args[2].ty == Ty::I64 =>
            {
                let e = format!(
                    "sup_crc32_i64_range({}, {}, {}, {})",
                    args[0].a, args[0].b, args[1].a, args[2].a
                );
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_crc32_bytes_range", 3)
                if args[0].ty.is_bytes() && args[1].ty == Ty::I64 && args[2].ty == Ty::I64 =>
            {
                let e = format!(
                    "sup_crc32_u8_range({}, {}, {}, {})",
                    args[0].a, args[0].b, args[1].a, args[2].a
                );
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_bytes_new", 1) if matches!(args[0].ty, Ty::I64 | Ty::Bool) => {
                let n = &args[0];
                let n_cst = match n.cst {
                    Some(Cst::I(k)) => Some(k.max(0) as usize),
                    _ => None,
                };
                let n_expr = match n_cst {
                    Some(k) => format!("{k}LL"),
                    None => format!("sup_max0({})", self.conv(n, Ty::I64)?),
                };
                let arr = self.alloc_array(pc, Ty::Bytes(true), n_cst, &n_expr, true)?;
                self.push(arr);
            }
            ("sys_be32_put", 3)
                if args[0].ty.is_bytes() && args[1].ty == Ty::I64 && args[2].ty == Ty::I64 =>
            {
                self.note_store(args[0].root, None);
                self.line(&format!(
                    "sup_be32_put_u8({}, {}, {}, {});",
                    args[0].a, args[0].b, args[1].a, args[2].a
                ));
                self.push(args[0].clone());
            }
            ("sys_be32_get", 2) if args[0].ty.is_bytes() && args[1].ty == Ty::I64 => {
                let e = format!(
                    "sup_be32_get_u8({}, {}, {})",
                    args[0].a, args[0].b, args[1].a
                );
                let v = self.eager(Ty::I64, &e);
                self.push(v);
            }
            ("sys_sha256", 1) if args[0].ty == Ty::Str => {
                let e = format!("sup_sha256_hex({})", args[0].a);
                let v = self.eager(Ty::Str, &e);
                self.push(v);
            }
            ("sys_sha256_bytes", 1) if args[0].ty.is_whole() => {
                let data = self.low_bytes(&args[0]);
                let cargs = vec![data.a, data.b.clone(), "0".into(), data.b];
                let v =
                    self.array_from(BYTES, "sup_sha256_u8_range", cargs, ALLOC_ROOT + pc as u32);
                self.push(v);
            }
            ("sys_sha256_range", 3)
                if args[0].ty.is_whole() && args[1].ty == Ty::I64 && args[2].ty == Ty::I64 =>
            {
                let data = self.low_bytes(&args[0]);
                let cargs = vec![data.a, data.b, args[1].a.clone(), args[2].a.clone()];
                let v = self.array_from(
                    Ty::Bytes(true),
                    "sup_sha256_u8_range",
                    cargs,
                    ALLOC_ROOT + pc as u32,
                );
                self.push(v);
            }
            ("sys_sha2_hex_of", 1) if args[0].ty.is_whole() => {
                let data = self.low_bytes(&args[0]);
                let v = self.eager(Ty::Str, &format!("sup_sha2_hex_of({}, {})", data.a, data.b));
                self.push(v);
            }
            ("sys_hmac_sha256", 2) if args[0].ty == Ty::Str && args[1].ty == Ty::Str => {
                let e = format!("sup_hmac_sha256_hex({}, {})", args[0].a, args[1].a);
                let v = self.eager(Ty::Str, &e);
                self.push(v);
            }
            ("sys_hmac_sha256_bytes", 2) if args[0].ty.is_whole() && args[1].ty.is_whole() => {
                let (key, msg) = (self.low_bytes(&args[0]), self.low_bytes(&args[1]));
                let cargs = vec![key.a, key.b, msg.a, msg.b];
                let v = self.array_from(BYTES, "sup_hmac_sha256_u8", cargs, ALLOC_ROOT + pc as u32);
                self.push(v);
            }
            ("sys_hmac_sha256_bytes", 2) | ("sys_hmac_sha256_bytes_range", 4)
                if args[0].ty.is_whole() && args[1].ty == Ty::Str =>
            {
                let key = self.low_bytes(&args[0]);
                let (lo, hi) = match &args[2..] {
                    [lo, hi] => (self.conv(lo, Ty::I64)?, self.conv(hi, Ty::I64)?),
                    _ => ("0".into(), "INT64_MAX".into()),
                };
                let cargs = vec![key.a, key.b, args[1].a.clone(), lo, hi];
                let v =
                    self.array_from(BYTES, "sup_hmac_sha256_text", cargs, ALLOC_ROOT + pc as u32);
                self.push(v);
            }
            ("sys_sha2_hex_prefix_eq", 4) if args[0].ty.is_whole() && args[2].ty == Ty::Str => {
                let mac = self.low_bytes(&args[0]);
                let nbytes = self.conv(&args[1], Ty::I64)?;
                let lo = self.conv(&args[3], Ty::I64)?;
                let e = format!(
                    "sup_hex_is({}, {}, {nbytes}, {}, {lo})",
                    mac.a, mac.b, args[2].a
                );
                let v = self.eager(Ty::Bool, &e);
                self.push(v);
            }
            // The code of a part of a text, compared with digits without making a list of it.
            ("sys_hmac_sha256_hex_prefix_eq_range", 7)
                if args[0].ty.is_whole() && args[1].ty == Ty::Str && args[5].ty == Ty::Str =>
            {
                let key = self.low_bytes(&args[0]);
                let lo = self.conv(&args[2], Ty::I64)?;
                let hi = self.conv(&args[3], Ty::I64)?;
                let nbytes = self.conv(&args[4], Ty::I64)?;
                let tlo = self.conv(&args[6], Ty::I64)?;
                let e = format!(
                    "sup_hmac_sha256_is({}, {}, {}, {lo}, {hi}, {nbytes}, {}, {tlo})",
                    key.a, key.b, args[1].a, args[5].a
                );
                let v = self.eager(Ty::Bool, &e);
                self.push(v);
            }
            ("sys_crc32_sb", 1) if args[0].ty == Ty::I64 => {
                let v = self.eager(Ty::I64, &format!("sup_crc32_sb({})", args[0].a));
                self.push(v);
            }
            ("sys_arr_new", 1 | 2) => {
                let n = &args[0];
                let fill = args.get(1).cloned().unwrap_or_else(V::unit);
                let typed = match fill.ty {
                    Ty::Unit => args.len() == 1,
                    ty => ty.is_scalar() || ty == Ty::Str || ty.is_struct(),
                };
                if !typed || !matches!(n.ty, Ty::I64 | Ty::Bool) {
                    return self.general_host(pc, &raw, &args);
                }
                let ty = match fill.ty {
                    Ty::F64 => Ty::ArrF64,
                    Ty::I64 => Ty::ArrI64,
                    Ty::Unit if args.len() == 1 => Ty::ArrI64,
                    Ty::Bool => Ty::ArrBool,
                    Ty::Str => Ty::ArrStr,
                    Ty::Struct(id) => Ty::ArrStruct(id),
                    other => {
                        return self.err(format!(
                            "sys_arr_new fill {other:?} is not a scalar, string or struct"
                        ));
                    }
                };
                let n_cst = match n.cst {
                    Some(Cst::I(k)) if (0..1 << 32).contains(&k) => Some(k as usize),
                    _ => None,
                };
                let n_expr = match n_cst {
                    Some(k) => format!("{k}LL"),
                    None => {
                        let n = format!("sup_new_len({})", self.conv(n, Ty::I64)?);
                        self.eager(Ty::I64, &n).a
                    }
                };
                let zero = matches!(
                    fill.cst,
                    Some(Cst::I(0)) | Some(Cst::B(false)) | None if fill.ty == Ty::Unit
                ) || matches!(fill.cst, Some(Cst::I(0)) | Some(Cst::B(false)))
                    || matches!(fill.cst, Some(Cst::F(f)) if f == 0.0 && f.is_sign_positive());
                let arr = self.alloc_array(pc, ty, n_cst, &n_expr, zero)?;
                if !zero {
                    let e = if self.plan.holds_arr(fill.ty) {
                        // Lists in the elements are changed in place, so each one has its own.
                        let Ty::Struct(id) = fill.ty else {
                            return self.err("a list of lists to fill");
                        };
                        if !self.plan.copyable(id, &mut Vec::new()) {
                            return self.err("copy of a recursive struct");
                        }
                        self.note_count();
                        format!("sup_dup_s{id}({})", fill.a)
                    } else if self.owns(fill.ty) {
                        self.note_count();
                        self.hold_expr(fill.ty, &fill.a)
                    } else {
                        self.store_elem_expr(ty, &fill)?
                    };
                    let k = self.fresh("k");
                    self.line(&format!(
                        "for (int64_t {k} = 0; {k} < {}; ++{k}) {}[{k}] = {e};",
                        arr.b, arr.a
                    ));
                }
                self.push(arr);
            }
            ("sys_arr_push", 2) if args[0].ty == Ty::ArrEmpty || args[0].ty.is_arr() => {
                self.arr_push(pc, self.stored_next(pc), args)?;
            }
            ("sys_arr_push", 2) if args[0].ty == Ty::Dyn => {
                let (to, new) = (self.changed(&args[0], &[&args[1]])?, self.part(&args[1])?);
                let v = self.eager(Ty::Dyn, &format!("super_push({to}, {new})"));
                self.push(v);
            }
            ("sys_arr_set", 3) if args[0].ty == Ty::Dyn => {
                let to = self.changed(&args[0], &[&args[1], &args[2]])?;
                let (at, new) = (self.box_lent(&args[1])?, self.part(&args[2])?);
                let v = self.eager(Ty::Dyn, &format!("super_arr_put({to}, {at}, {new})"));
                self.push(v);
            }
            ("sys_arr_set", 3) => {
                let (base, idx, val) = (&args[0], &args[1], &args[2]);
                if !base.ty.is_arr() {
                    return self.err("sys_arr_set on a non-array");
                }
                let i = self.idx_expr(idx)?;
                if base.ty.elem().is_some_and(|e| self.owns(e)) {
                    self.elems_change();
                }
                let e = self.store_elem_expr(base.ty, val)?;
                self.note_store(base.root, lin_of(idx));
                self.emit_elem_store(base, &i, &e, false);
                self.push(base.clone());
            }
            // peer `@memset(a[0..n], v)` — bulk fill; 0/-1 use libc memset.
            ("sys_arr_memset", 3)
                if args[0].ty == Ty::ArrI64 && args[1].ty == Ty::I64 && args[2].ty == Ty::I64 =>
            {
                self.note_store(args[0].root, None);
                let n = self.conv(&args[1], Ty::I64)?;
                let v = self.conv(&args[2], Ty::I64)?;
                self.line(&format!(
                    "sup_arr_memset_i64({}, {}, {n}, {v});",
                    args[0].a, args[0].b
                ));
                self.push(args[0].clone());
            }
            ("sys_i64_merge", 5) if args[0].ty == Ty::ArrI64 && args[1].ty == Ty::ArrI64 => {
                let lo = self.conv(&args[2], Ty::I64)?;
                let mid = self.conv(&args[3], Ty::I64)?;
                let hi = self.conv(&args[4], Ty::I64)?;
                self.note_store(args[0].root, None);
                self.line(&format!(
                    "sup_i64_merge({}, {}, {}, {lo}, {mid}, {hi});",
                    args[0].a, args[0].b, args[1].b
                ));
                self.push(args[0].clone());
            }
            ("sys_arr_truncate", 2) if args[0].ty.is_arr() => {
                self.arr_cut(pc, self.stored_next(pc), &args[0], &args[1])?;
            }
            ("sys_arr_pop", 1) if args[0].ty == Ty::ArrEmpty => self.push(V::empty_arr()),
            ("sys_arr_pop", 1) if args[0].ty.is_arr() => {
                let fewer = self.eager(Ty::I64, &format!("({} - 1)", args[0].b));
                self.arr_cut(pc, self.stored_next(pc), &args[0], &fewer)?;
            }
            // sys_i64_gather(dst, src, idx) -> dst  (dst[i] = src[idx[i]])
            ("sys_i64_gather", 3)
                if args[0].ty == Ty::ArrI64
                    && args[1].ty == Ty::ArrI64
                    && args[2].ty == Ty::ArrI64 =>
            {
                self.note_store(args[0].root, None);
                self.line(&format!(
                    "sup_i64_gather({}, {}, {}, {}, {}, {});",
                    args[0].a, args[0].b, args[1].a, args[1].b, args[2].a, args[2].b
                ));
                self.push(args[0].clone());
            }
            // Dense: idx in-range — no OOB branch (filter/join take_dense).
            ("sys_i64_gather_dense", 3)
                if args[0].ty == Ty::ArrI64
                    && args[1].ty == Ty::ArrI64
                    && args[2].ty == Ty::ArrI64 =>
            {
                self.note_store(args[0].root, None);
                self.line(&format!(
                    "sup_i64_gather_dense({}, {}, {}, {}, {}, {});",
                    args[0].a, args[0].b, args[1].a, args[1].b, args[2].a, args[2].b
                ));
                self.push(args[0].clone());
            }
            ("sys_f64_gather", 3)
                if args[0].ty == Ty::ArrF64
                    && args[1].ty == Ty::ArrF64
                    && args[2].ty == Ty::ArrI64 =>
            {
                self.note_store(args[0].root, None);
                self.line(&format!(
                    "sup_f64_gather({}, {}, {}, {}, {}, {});",
                    args[0].a, args[0].b, args[1].a, args[1].b, args[2].a, args[2].b
                ));
                self.push(args[0].clone());
            }
            ("sys_f64_gather_dense", 3)
                if args[0].ty == Ty::ArrF64
                    && args[1].ty == Ty::ArrF64
                    && args[2].ty == Ty::ArrI64 =>
            {
                self.note_store(args[0].root, None);
                self.line(&format!(
                    "sup_f64_gather_dense({}, {}, {}, {}, {}, {});",
                    args[0].a, args[0].b, args[1].a, args[1].b, args[2].a, args[2].b
                ));
                self.push(args[0].clone());
            }
            _ => {
                return self.general_host(pc, &raw, &args);
            }
        }
        Ok(())
    }

    /// A host function that has no typed form: its arguments and its result are general values.
    fn general_host(&mut self, pc: usize, raw: &str, args: &[V]) -> Res<()> {
        self.note_impure();
        if !self.is_module
            && self
                .plan
                .analysis
                .may_end_arena(&self.chunk.ops[pc], self.interner)
        {
            return self.err("ends a request or connection");
        }
        let n = args.len();
        let arr = self.fresh("hargs");
        self.line(&format!("SuperVal {arr}[{}];", n.max(1)));
        for (i, a) in args.iter().enumerate() {
            let b = self.box_shared(a)?;
            self.line(&format!("{arr}[{i}] = {b};"));
        }
        self.drop_dead(pc);
        let made = self.apart(args, &super::host_call(raw, &arr, n));
        let v = self.eager(Ty::Dyn, &made);
        // The call may have moved arguments out; the rest is still ours.
        for (i, a) in args.iter().enumerate() {
            if !(a.ty.is_scalar() || a.ty == Ty::Unit) {
                self.line(&format!("super_drop({arr}[{i}]);"));
            }
        }
        self.push(v);
        Ok(())
    }

    // ----- returns / terminators --------------------------------------------------------

    /// `*m{i} = l{i};` write-backs of `@` value parameters before a `return`; `None` while a
    /// parameter's class is still pending this pass (the path is dropped).
    fn ret_epilogue(&mut self) -> Res<Option<String>> {
        let mut epilogue = String::new();
        let writebacks = self.mut_value_params.clone();
        for (i, ty) in writebacks {
            if self.st.locals[i] == Ty::Bot {
                // Pending callee / field widening this pass; a later pass resolves it.
                self.saw_bot = true;
                self.live = false;
                return Ok(None);
            }
            if self.st.locals[i] != ty {
                return self.err("`@` scalar parameter changed class");
            }
            let (n, len) = names(&format!("l{i}"), ty);
            let _ = write!(epilogue, "*m{i} = {n}; ");
            if ty.is_arr() {
                let _ = write!(epilogue, "*m{i}_n = {len}; ");
            }
        }
        Ok(Some(epilogue))
    }

    /// The result `v` as class `t`, in a variable that the frame no longer owns.
    fn returned(&mut self, v: V, t: Ty) -> Res<String> {
        let v = self.with_rows(v, t);
        let ret = self.fresh("ret");
        let (r, n) = names(&ret, t);
        self.declare(&r, &t.cty(), t.zero());
        if t == Ty::Dyn && v.ty != Ty::Dyn {
            // Another return gives a boxed value.
            let e = self.box_given(&v)?;
            self.line(&format!("{r} = {e};"));
            return Ok(r);
        }
        if t.is_scalar() {
            let e = self.conv(&v, t)?;
            self.line(&format!("{r} = {e};"));
            return Ok(r);
        }
        if t.is_arr() && self.is_module {
            return self.err("module returns an array");
        }
        if v.ty != t || !matches!(t, Ty::Str | Ty::Struct(_) | Ty::Dyn) && !t.is_arr() {
            return self.err("return class mismatch");
        } else {
            let own = self.take(&v);
            self.line(&format!("{r} = {own};"));
            if t.is_arr() {
                self.line(&format!("*ret_len = {};", v.b));
                return Ok(r);
            }
        }
        if t.is_arr() {
            self.line(&format!("*ret_len = {n};"));
        }
        Ok(r)
    }

    /// A call that may end a request or connection: release first what may live there and is not
    /// read again.
    fn drop_dead(&mut self, pc: usize) {
        if !self
            .plan
            .analysis
            .may_end_arena(&self.chunk.ops[pc], self.interner)
        {
            return;
        }
        for (name, ty) in self.st.held.clone().iter() {
            let slot = name[1..].split('_').next().and_then(|s| s.parse().ok());
            let Some(slot) = slot else { continue };
            if self.is_mut_param_slot(slot as usize)
                || self.is_replaced(slot as usize)
                || self.owned.iter().any(|(n, _)| *n == name)
                || slot_live_after(self.chunk, pc + 1, slot, self.end, self.nslots)
            {
                continue;
            }
            let code = self.drop_code(ty, name, &format!("{name}_n"));
            self.line(&code);
            self.empty_local(name, ty);
        }
    }

    /// `fail msg` (always followed by `Return`): leave the message in `sup_err_msg` and return a
    /// placeholder value; callers branch on the captured status before using the result.
    fn do_fail(&mut self) -> Res<()> {
        let m = self.pop()?;
        if m.ty == Ty::Bot {
            self.saw_bot = true;
            self.live = false;
            return Ok(());
        }
        if self.is_module {
            return self.err("`fail` in module code");
        }
        if m.ty != Ty::Str {
            return self.err(format!("`fail` with a {:?} message", m.ty));
        }
        for f in &mut self.loops {
            f.early_exit = true;
        }
        let message = self.take(&m);
        let Some(epilogue) = self.ret_epilogue()? else {
            return Ok(());
        };
        self.fails = true;
        self.note_impure();
        let leave = self.leave_code();
        self.line(&format!(
            "sup_err_msg = {message}; {epilogue}{leave}{FAIL_RET}"
        ));
        self.live = false;
        Ok(())
    }

    /// Whether the optional value `v` is `none`.
    fn is_none(&self, v: &V) -> V {
        let mut test = V::new(Ty::Bool, format!("(!{}.is)", v.a));
        test.deps.clone_from(&v.deps);
        let variable = v.rmw.filter(|s| names(&format!("l{s}"), v.ty).0 == v.a);
        test.tells = variable.map(|s| {
            Rc::new(Tells {
                yes: BTreeSet::new(),
                no: BTreeSet::from([s]),
            })
        });
        test
    }

    /// Compares an optional value without making a general one, if that can be.
    fn optional_binary(&self, k: BinK, a: &V, b: &V) -> Option<V> {
        let (v, other) = match (a.ty, b.ty) {
            (Ty::Opt(_), _) => (a, b),
            (_, Ty::Opt(_)) => (b, a),
            _ => return None,
        };
        let is_equal = match k {
            BinK::Eq => true,
            BinK::Ne => false,
            _ => return None,
        };
        if other.ty == Ty::Unit {
            let test = self.is_none(v);
            return Some(if is_equal { test } else { negated(&test) });
        }
        let Ty::Opt(part) = v.ty else { return None };
        if !other.ty.is_scalar() || other.ty != part.ty() {
            return None;
        }
        let mut test = V::new(Ty::Bool, format!("({0}.is && {0}.v == {1})", v.a, other.a));
        test.deps = merge_deps(&v.deps, &other.deps);
        // Equal to a value: it has one.
        let told = self.is_none(v).tells;
        test.tells = told.map(|told| {
            Rc::new(Tells {
                yes: told.no.clone(),
                no: BTreeSet::new(),
            })
        });
        Some(if is_equal { test } else { negated(&test) })
    }

    /// `IsAbsent` (does not pop): `none` / error test of the top of stack.
    fn is_absent(&mut self) -> Res<()> {
        let mut v = self.vs.last().cloned().ok_or("IsAbsent on empty stack")?;
        if let Ty::Opt(part) = v.ty {
            let next = self.chunk.ops.get(self.pc + 1..self.pc + 3);
            if matches!(next, Some([Op::JumpIfFalse(_), Op::Pop])) {
                // `x or y`: beyond the jump it is the value, and nobody looks at it here.
                let test = self.is_none(&v);
                let mut value = V::new(part.ty(), format!("{}.v", v.a));
                value.deps.clone_from(&v.deps);
                // So is the value that this is a copy of, if it goes together with the copy.
                let both = self.pc > 0
                    && matches!(self.chunk.ops[self.pc - 1], Op::Dup)
                    && matches!(self.chunk.ops.get(self.pc + 3), Some(Op::Pop));
                let below = self.vs.len().wrapping_sub(2);
                if let Some(under) = self.vs.get_mut(below)
                    && both
                    && matches!(under.ty, Ty::Opt(_))
                {
                    *under = value.clone();
                }
                if let Some(top) = self.vs.last_mut() {
                    *top = value;
                }
                self.push(test);
                return Ok(());
            }
            v = self.general(&v)?;
            if let Some(top) = self.vs.last_mut() {
                *top = v.clone();
            }
        }
        let r = if !v.ferr.is_empty() {
            let mut test = format!("{} != nullptr", v.ferr);
            if v.ty == Ty::Dyn {
                let _ = write!(
                    test,
                    " || {0}.tag == SUPER_TAG_NULL || {0}.tag == SUPER_TAG_ERR",
                    v.a
                );
            }
            V::new(Ty::Bool, format!("({test})"))
        } else {
            match v.ty {
                Ty::Bot => {
                    self.saw_bot = true;
                    V::bot()
                }
                Ty::Top => return self.err("IsAbsent on a value-less result"),
                Ty::Dyn => V::new(
                    Ty::Bool,
                    format!(
                        "({0}.tag == SUPER_TAG_NULL || {0}.tag == SUPER_TAG_ERR)",
                        v.a
                    ),
                ),
                // `none` / `()` is absent; every unboxed value class is present.
                Ty::Unit => {
                    let mut c = V::from_cst(Cst::B(true));
                    c.probe = true;
                    c
                }
                _ => {
                    let mut c = V::from_cst(Cst::B(false));
                    c.probe = true;
                    c
                }
            }
        };
        self.push(r);
        Ok(())
    }

    /// `IsFn` (does not pop): only a boxed value can be a function.
    fn is_fn(&mut self) -> Res<()> {
        let v = self.pop()?;
        self.push(v.clone());
        let r = match v.ty {
            Ty::Bot => {
                self.saw_bot = true;
                V::bot()
            }
            Ty::Dyn => V::new(Ty::Bool, format!("({}.tag == SUPER_TAG_FN)", v.a)),
            ty => {
                let is_fn = matches!(ty, Ty::Struct(id)
                    if self.plan.structs[id as usize].function.is_some());
                let mut c = V::from_cst(Cst::B(is_fn));
                c.probe = true;
                c
            }
        };
        self.push(r);
        Ok(())
    }

    fn do_return(&mut self, pc: usize) -> Res<()> {
        if self.is_module
            && let Some(rv) = self.module_exit.take()
        {
            for f in &mut self.loops {
                f.early_exit = true;
            }
            let leave = self.leave_code();
            self.line(&format!("{leave}return {rv};"));
            self.ret_cur = Ty::Unit;
            self.plan.insts[self.inst].exit_super_val = true;
            self.live = false;
            return Ok(());
        }
        let mut v = if self.vs.is_empty() {
            V::unit()
        } else {
            self.pop_or_none()?
        };
        if let Ty::Opt(part) = v.ty {
            v = match self.is_module {
                true => self.whole(v)?,
                false => self.with_status(&v, part),
            };
        }
        if self.plan.unused_results.contains(&pc) && v.ferr.is_empty() {
            v = V::unit();
        }
        // Nothing below the result is read any more.
        self.vs.clear();
        // A general value may be the exit status.
        if self.is_module && !v.ty.is_scalar() && !matches!(v.ty, Ty::Bot | Ty::Dyn) {
            v = V::unit();
        }
        if v.ty == Ty::ArrEmpty {
            // `[]` is what the other results are, or what the function says.
            let inst = &self.plan.insts[self.inst];
            let says = inst
                .fi
                .and_then(|fi| Ty::from_tag(self.chunk.functions[fi].ret_tag));
            let known = [self.ret_cur, inst.ret, says.unwrap_or_default()];
            if let Some(ty) = known.into_iter().find(|ty| ty.is_arr()) {
                v = self.eager_arr(ty, "nullptr", "0", UNKNOWN_ROOT);
            }
        }
        if v.ty == Ty::ArrEmpty {
            // What the variable holds in a later pass shows in that pass.
            v.deps.clear();
            v = self.settled_empty(v)?;
        }
        if v.ty == Ty::Bot || v.ty == Ty::ArrEmpty {
            self.saw_bot = true;
            self.live = false;
            return Ok(());
        }
        for f in &mut self.loops {
            f.early_exit = true;
        }
        if v.ty == Ty::Range {
            v = self.general(&v)?;
        }
        // Conflicting classes (`if c { s.x = 1 }` as the last statement: struct ⊔ null) make
        // the result value-less: callers see `Top`, and any real use of it boxes the caller.
        // `none` beside one value class is an optional (`T?`) result instead.
        let (joined, none) = ret_join(self.ret_cur, v.ty, !self.is_module);
        self.ret_roots.insert(v.root);
        self.ret_cur = joined;
        if joined == Ty::Dyn && v.ty != Ty::Dyn && v.ty.has_boxed_form() && !v.ferr.is_empty() {
            // Nobody looks at the value next to a failure, so none is made.
            let boxed = self.part(&v)?;
            let made = format!("({} ? SUPER_NULL : {boxed})", v.ferr);
            let mut made = self.eager(Ty::Dyn, &made);
            (made.ferr, made.fnone, made.ffails) = (v.ferr.clone(), v.fnone, v.ffails);
            self.popped.push(std::mem::replace(&mut v, made));
        }
        // The status goes first: the result may be part of what the epilogue hands back.
        let result = match joined {
            Ty::Unit | Ty::Top => None,
            _ if v.ty == Ty::Unit => None,
            t => Some(self.returned(v.clone(), t)?),
        };
        let Some(epilogue) = self.ret_epilogue()? else {
            return Ok(());
        };
        // `return f()` of a fallible call re-raises the callee's status.
        let reraise = (!self.is_module && !v.ferr.is_empty()).then(|| {
            let status = V::new(Ty::Str, v.ferr.clone());
            self.owned.retain(|(name, _)| *name != status.a);
            status.a
        });
        if reraise.is_some() {
            self.fails |= v.ffails;
            self.nones |= v.fnone;
            self.note_impure();
        }
        if none {
            self.nones = true;
            self.note_impure();
            if v.ty == Ty::Unit {
                let status = match &reraise {
                    Some(e) => format!("({e} ? {e} : sup_none_msg)"),
                    None => "sup_none_msg".into(),
                };
                let leave = self.leave_code();
                self.line(&format!(
                    "sup_err_msg = {status}; {epilogue}{leave}{FAIL_RET}"
                ));
                self.live = false;
                return Ok(());
            }
        }
        if let Some(e) = reraise {
            self.line(&format!("sup_err_msg = {e};"));
        }
        let leave = self.leave_code();
        let end = match result {
            Some(r) => format!("return {r};"),
            None => "return;".to_string(),
        };
        self.line(&format!("{epilogue}{leave}{end}"));
        self.live = false;
        Ok(())
    }

    // ----- the walker -------------------------------------------------------------------

    fn step(&mut self, pc: usize) -> Res<()> {
        let op = self.chunk.ops[pc].clone();
        match op {
            Op::Nop => {}
            Op::LoadConst(c) => {
                let mut v = self.const_v(pc, c)?;
                v.step = Some(Step::Const(c));
                self.push(v);
            }
            Op::LoadLocal(_) if self.passing.as_ref().is_some_and(|(at, _)| *at == pc) => {
                let passed = self.passing.take();
                self.vs.extend(passed.map(|(_, v)| v));
            }
            Op::LoadLocal(s) => {
                let mut v = self.read_local(pc, s)?;
                if v.ty == Ty::Str
                    && self.append_slots.contains(&s)
                    && append_run(self.chunk, &self.targets, pc, self.end).is_some()
                {
                    v.app = Some(s);
                }
                self.push(v);
            }
            Op::StoreLocal(s) if self.stays_in_loop(pc, s) => {
                // Rows that were all empty may have got elements.
                let list = self.pop()?;
                if self.st.locals[s as usize] == Ty::ArrEmpties && list.ty == Ty::ArrAI {
                    self.rows_are(s, Ty::ArrAI);
                }
            }
            Op::StoreLocal(s)
                if self.plan.unused_results.contains(&pc)
                    && self.vs.last().is_some_and(|v| v.ferr.is_empty()) =>
            {
                self.pop_lazy()?;
                self.store_local(s, V::unit())?;
            }
            Op::StoreLocal(s) => {
                let v = self.pop_or_none()?;
                if let Some(at) = self.returns_to_field(pc, s, &v) {
                    self.passing = Some((at, v));
                } else {
                    self.store_local_at(pc, s, v)?;
                }
            }
            Op::Move(d, s) => {
                let v = self.load_local(s)?;
                self.store_local(d, v)?;
            }
            Op::LoadGlobal(sym) => self.load_global(pc, sym)?,
            Op::StoreGlobal(sym) => self.store_global(sym)?,
            Op::Add => self.binary(BinK::Add)?,
            Op::Sub => self.binary(BinK::Sub)?,
            Op::Mul => self.binary(BinK::Mul)?,
            Op::Div => self.binary(BinK::Div)?,
            Op::Rem => self.binary(BinK::Rem)?,
            Op::Eq => self.binary(BinK::Eq)?,
            Op::Ne => self.binary(BinK::Ne)?,
            Op::Lt => self.binary(BinK::Lt)?,
            Op::Le => self.binary(BinK::Le)?,
            Op::Gt => self.binary(BinK::Gt)?,
            Op::Ge => self.binary(BinK::Ge)?,
            Op::AddImm(n) | Op::SubImm(n) | Op::MulImm(n) => {
                self.push(V::from_cst(Cst::I(n)));
                let k = match op {
                    Op::AddImm(_) => BinK::Add,
                    Op::SubImm(_) => BinK::Sub,
                    _ => BinK::Mul,
                };
                self.binary(k)?;
            }
            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr => {
                self.bit_binary(&op)?
            }
            Op::MakeDuration(unit) => {
                let n = self.pop()?;
                if n.ty == Ty::Bot {
                    self.saw_bot = true;
                    self.push(V::bot());
                    return Ok(());
                }
                let n = self.conv(&n, Ty::F64)?;
                let v = self.eager(Ty::Dyn, &super::boxed::duration(unit, &n));
                self.push(v);
            }
            Op::BitNot => {
                let a = self.pop()?;
                if a.ty == Ty::Bot {
                    self.saw_bot = true;
                    self.push(V::bot());
                } else if !matches!(a.ty, Ty::I64 | Ty::Bool) {
                    let a = self.general(&a)?;
                    self.note_impure();
                    self.line(&format!("super_check_nums(\"~\", super_int(0), {});", a.a));
                    let v = self.eager(Ty::I64, &format!("(~super_as_i({}))", a.a));
                    self.push(v);
                } else if let Some(c) = a.cst {
                    self.push(V::from_cst(Cst::I(!c.as_i())));
                } else {
                    let mut v = V::new(Ty::I64, format!("(~{})", self.num_expr(&a, false)));
                    v.deps = a.deps.clone();
                    self.push(v);
                }
            }
            Op::Hold(held, absent) => self.hold(held, absent)?,
            Op::ToFloat => self.to_float()?,
            Op::Neg => {
                let a = self.pop()?;
                match (a.ty, a.cst) {
                    (Ty::Bot, _) => {
                        self.saw_bot = true;
                        self.push(V::bot());
                    }
                    (_, Some(Cst::I(n))) => self.push(V::from_cst(Cst::I(n.wrapping_neg()))),
                    (_, Some(Cst::F(f))) => self.push(V::from_cst(Cst::F(-f))),
                    (Ty::I64, _) | (Ty::F64, _) => {
                        let mut v = V::new(a.ty, format!("(-({}))", a.a));
                        v.deps = a.deps.clone();
                        v.lin = lin_of(&a).map(|l| l.scale(-1));
                        self.push(v);
                    }
                    _ => {
                        let a = self.general(&a)?;
                        let v = self.eager(Ty::Dyn, &format!("super_neg({})", a.a));
                        self.push(v);
                    }
                }
            }
            // Unit variants coerce to their `i64` tag: matching / reading the tag of an integer
            // is a plain compare / the integer itself (the VM's `Value::Int` arms).
            Op::IsVariant(tag) => {
                let a = self.pop()?;
                match a.ty {
                    Ty::Bot => {
                        self.saw_bot = true;
                        self.push(V::bot());
                    }
                    Ty::I64 => {
                        let mut v = V::new(Ty::Bool, format!("({} == {tag}LL)", a.a));
                        v.deps = a.deps.clone();
                        self.push(v);
                    }
                    Ty::Dyn => {
                        let e = format!("super_is_variant({}, {tag})", a.a);
                        let v = self.eager(Ty::Bool, &e);
                        self.push(v);
                    }
                    _ => {
                        let a = self.general(&a)?;
                        let e = format!("super_is_variant({}, {tag})", a.a);
                        let v = self.eager(Ty::Bool, &e);
                        self.push(v);
                    }
                }
            }
            Op::SumTag => {
                let a = self.pop()?;
                match a.ty {
                    Ty::Bot => {
                        self.saw_bot = true;
                        self.push(V::bot());
                    }
                    Ty::I64 => self.push(a),
                    Ty::Dyn => {
                        let v = self.eager(Ty::I64, &format!("super_sum_tag({})", a.a));
                        self.push(v);
                    }
                    _ => {
                        let a = self.general(&a)?;
                        let v = self.eager(Ty::I64, &format!("super_sum_tag({})", a.a));
                        self.push(v);
                    }
                }
            }
            Op::Not => {
                let a = self.pop()?;
                if a.ty == Ty::Bot {
                    self.saw_bot = true;
                    self.push(V::bot());
                } else {
                    let t = self.truthy(&a)?;
                    let mut test = V::new(Ty::Bool, t);
                    (test.deps, test.tells) = (a.deps, a.tells);
                    self.push(negated(&test));
                }
            }
            Op::And | Op::OrLog => {
                let b = self.pop()?;
                let a = self.pop()?;
                if a.ty == Ty::Bot || b.ty == Ty::Bot {
                    self.saw_bot = true;
                    self.push(V::bot());
                } else {
                    let (ta, tb) = (self.truthy(&a)?, self.truthy(&b)?);
                    let o = if matches!(op, Op::And) { "&&" } else { "||" };
                    let mut v = V::new(Ty::Bool, format!("({ta} {o} {tb})"));
                    v.deps = merge_deps(&a.deps, &b.deps);
                    v.tells = both_tell(&a, &b, matches!(op, Op::And));
                    self.push(v);
                }
            }
            Op::Jump(t) => match self.way_to_return(t as usize) {
                Some(way) => {
                    for at in way {
                        self.pc = at;
                        self.step_on(at)?;
                    }
                    self.pc = pc;
                }
                None => self.emit_jump(pc, t as usize, None)?,
            },
            Op::JumpIfFalse(t) | Op::JumpIfTrue(t) => {
                let c = self.pop()?;
                if c.ty == Ty::Bot {
                    self.saw_bot = true;
                    return Ok(());
                }
                if let (true, Some(Cst::B(b))) = (c.probe, c.cst) {
                    // Statically present / absent: only one arm of the `or` is reachable.
                    if b == matches!(op, Op::JumpIfTrue(_)) {
                        self.emit_jump(pc, t as usize, None)?;
                    }
                    return Ok(());
                }
                let tr = self.truthy(&c)?;
                let when = matches!(op, Op::JumpIfTrue(_));
                let cond = if when { tr } else { format!("!{tr}") };
                self.branch(pc, t as usize, &c, when, cond)?;
            }
            Op::JumpIfLt(t) | Op::JumpIfGe(t) | Op::JumpIfEq(t) | Op::JumpIfNe(t) => {
                let k = match op {
                    Op::JumpIfLt(_) => BinK::Lt,
                    Op::JumpIfGe(_) => BinK::Ge,
                    Op::JumpIfEq(_) => BinK::Eq,
                    _ => BinK::Ne,
                };
                self.binary(k)?;
                let c = self.pop()?;
                if c.ty == Ty::Bot {
                    self.saw_bot = true;
                    return Ok(());
                }
                self.branch(pc, t as usize, &c, true, c.a.clone())?;
            }
            Op::Call(fi, n) => self.call(pc, fi as usize, n as usize, None)?,
            Op::CallMut(fi, n, wb) => self.call(pc, fi as usize, n as usize, Some(wb as usize))?,
            Op::CallHost(sym, n) => self.host_call(pc, sym, n as usize)?,
            Op::Return | Op::Halt => self.do_return(pc)?,
            Op::Panic => {
                let why = self.pop()?;
                if why.ty == Ty::Bot {
                    self.saw_bot = true;
                } else if why.ty == Ty::Str {
                    let why = self.conv(&why, Ty::Str)?;
                    self.line(&format!("sup_panic({why});"));
                } else {
                    let why = self.box_lent(&why)?;
                    self.line(&format!("sup_panic(super_text({why}));"));
                }
                self.note_impure();
                self.vs.clear();
                self.live = false;
            }
            Op::Pop => {
                self.pop_lazy()?;
            }
            Op::Dup => {
                let v = self.vs.last().cloned().ok_or("dup on empty stack")?;
                if self.copy_is_dropped(pc) {
                    self.vs.pop();
                    self.vs.push(V::unit());
                }
                // Only one copy of a grown array may keep its spare capacity.
                let mut dup = v;
                dup.c.clear();
                self.push(dup);
            }
            Op::MakeArray(n) => self.make_array(pc, n as usize)?,
            Op::MakeStruct(name, n) => self.make_struct(pc, name, n as usize)?,
            Op::GetField(f) => self.get_field(pc, f)?,
            Op::SetField(f) => self.set_field(pc, f)?,
            Op::IndexGet => self.index_get(pc, false)?,
            Op::LoadSliceUnchecked => self.index_get(pc, true)?,
            Op::IndexSet => self.index_set(false)?,
            Op::StoreSliceUnchecked => self.index_set(true)?,
            Op::MakeRange => {
                let e = self.pop()?;
                let s = self.pop()?;
                if s.ty == Ty::Bot || e.ty == Ty::Bot {
                    self.saw_bot = true;
                    self.push(V::bot());
                } else {
                    let mut bound = |v: &V| match v.ty {
                        Ty::Dyn => Ok(self.eager(Ty::I64, &format!("super_as_i({})", v.a)).a),
                        _ => self.idx_expr(v),
                    };
                    let (lo, hi) = (bound(&s)?, bound(&e)?);
                    let mut v = V::new(Ty::Range, lo);
                    v.b = hi;
                    // `cst` = lo bound; `lin` (constant-only) = hi bound for trip-count proofs.
                    v.cst = s.cst.map(|c| Cst::I(c.as_i()));
                    if let Some(Cst::I(h)) = e.cst {
                        v.lin = Some(Lin::constant(h));
                    }
                    v.deps = merge_deps(&s.deps, &e.deps);
                    self.push(v);
                }
            }
            Op::ParEachBegin(_) => self.par_next = true,
            Op::IterBegin => self.iter_begin(pc)?,
            Op::IterNext(done) => self.iter_next(pc, done as usize)?,
            Op::IterPop => {
                let Some(it) = self.st.iters.pop() else {
                    return self.err("IterPop without iterator");
                };
                self.end_iter(pc, &it)?;
            }
            Op::PushIt => self.push_it()?,
            Op::PushIndex => self.push_index()?,
            Op::IterSetIt => self.iter_set_it(pc)?,
            Op::IsAbsent => self.is_absent()?,
            Op::IsFn => self.is_fn()?,
            Op::Fail => self.do_fail()?,
            Op::OrElse => {
                // Reached only on the present path of `or err`: the value passes through.
                let v = self.pop()?;
                match v.ty {
                    Ty::Bot => {
                        self.saw_bot = true;
                        self.push(V::bot());
                    }
                    Ty::Top => return self.err("OrElse on a value-less result"),
                    _ => {
                        let mut v = v;
                        v.ferr.clear();
                        self.push(v);
                    }
                }
            }
            Op::Print => {
                let v = self.pop()?;
                if v.ty == Ty::Bot {
                    self.saw_bot = true;
                    self.push(V::unit());
                    return Ok(());
                }
                self.note_impure();
                let boxed = self.box_lent(&v)?;
                self.line(&format!("super_print({boxed});"));
                self.push(V::unit());
            }
            Op::AssertEq => {
                let b = self.pop()?;
                let a = self.pop()?;
                if a.ty == Ty::Bot || b.ty == Ty::Bot {
                    self.saw_bot = true;
                    return Ok(());
                }
                self.note_impure();
                let (left, right) = (self.box_lent(&a)?, self.box_lent(&b)?);
                self.push(a);
                self.push(b);
                self.binary(BinK::Eq)?;
                let c = self.pop()?;
                self.line(&format!(
                    "if ({}) ++super_asserts_passed; else super_assert_eq({left}, {right});",
                    c.a
                ));
                self.push(V::from_cst(Cst::B(true)));
            }
            Op::MakeMap(n) => self.make_general(pc, n as usize, General::Map)?,
            Op::MakeSum {
                name,
                variant,
                tag,
                n_fields,
            } => self.make_general(pc, n_fields as usize, General::Sum(name, variant, tag))?,
            Op::MakeFn(f) => self.make_fn(f as usize, 0)?,
            Op::MakeClosure(f, n) => self.make_fn(f as usize, n as usize)?,
            Op::CallValue(n) => self.call_value(pc, n as usize)?,
            other => return self.err(format!("unsupported op {other:?}")),
        }
        Ok(())
    }

    fn load_global(&mut self, pc: usize, sym: super_core::SymId) -> Res<()> {
        let idx = sym.index();
        self.plan.needs.globals.insert(idx);
        if self.plan.globals.get(&idx).is_some_and(|g| g.ty == Ty::Dyn) {
            self.note_impure();
            let gives = self.plan.global_moves.contains(&pc);
            let how = if gives {
                "super_take(&"
            } else {
                "super_clone("
            };
            let mut v = self.eager(Ty::Dyn, &format!("{how}super_globals[{idx}])"));
            v.place = Some(Rc::new(Place::of(Root::Global(sym))));
            if !gives {
                // The variable keeps it, so that a change would copy it.
                v.arr_field = PART_OF.into();
            }
            self.push(v);
            return Ok(());
        }
        if self.plan.banned.contains(&idx) {
            // Written by boxed code: read through the boxed mirror and unbox.
            let ty = self.plan.globals.get(&idx).map(|g| g.ty).unwrap_or(Ty::Bot);
            let src = format!("super_globals[{idx}]");
            let expr = match ty {
                Ty::I64 => format!("super_as_i({src})"),
                Ty::F64 => format!("super_as_f({src})"),
                Ty::Bool => format!("(super_truthy({src}) != 0)"),
                Ty::Str => format!("(({src}).as.s)"),
                Ty::Bot => {
                    self.saw_bot = true;
                    self.push(V::bot());
                    return Ok(());
                }
                _ => {
                    self.push(V::top());
                    return Ok(());
                }
            };
            let v = if self.owns(ty) {
                self.lend(ty, &expr, &[])
            } else {
                self.eager(ty, &expr)
            };
            self.push(v);
            return Ok(());
        }
        let Some(g) = self.plan.globals.get(&idx).cloned() else {
            self.saw_bot = true;
            self.push(V::bot());
            return Ok(());
        };
        match g.ty {
            Ty::Bot => {
                self.saw_bot = true;
                self.push(V::bot());
            }
            Ty::Top | Ty::Range => self.push(V::top()),
            Ty::Unit => self.push(V::unit()),
            ty => {
                if let (Some(c), true) = (g.cst, ty.is_scalar()) {
                    self.push(V::from_cst(c));
                    return Ok(());
                }
                let gname = self.plan.global_name(idx, sym);
                let base = self.fresh("t");
                let (pa, pb) = self.declare_pair(&base, ty);
                self.assign(&pa, &gname);
                let mut v = if ty.is_arr() {
                    self.assign(&pb, &format!("{gname}_n"));
                    V::arr(ty, pa, pb, GLOBAL_ROOT + idx)
                } else {
                    V::new(ty, pa)
                };
                // Arrays in globals stay where they are once the module code has run.
                if self.owns(ty) && (self.is_module || !ty.is_arr()) {
                    self.lent_by(&mut v, &[]);
                }
                if ty.is_struct() {
                    v.place = Some(Rc::new(Place::of(Root::Global(sym))));
                }
                self.push(v);
            }
        }
        Ok(())
    }

    fn store_global(&mut self, sym: super_core::SymId) -> Res<()> {
        let idx = sym.index();
        self.plan.needs.globals.insert(idx);
        let v = self.pop()?;
        let v = self.settled_empty(v)?;
        let banned = self.plan.banned.contains(&idx);
        if v.ty == Ty::Bot {
            self.saw_bot = true;
            return Ok(());
        }
        if !self.is_module {
            self.note_impure();
        }
        if v.ty == Ty::ArrEmpty {
            self.saw_bot = true;
            return Ok(());
        }
        let known = self.plan.globals.get(&idx).map_or(Ty::Bot, |g| g.ty);
        let simple = v.ty.is_scalar() || v.ty == Ty::Str;
        // General code reads and writes such a variable too, or its class is not always the same.
        let general = v.ty == Ty::Dyn
            || known == Ty::Dyn
            || self.plan.holds_arr(v.ty) && !self.is_module
            || banned && !simple
            || matches!(known.join(v.ty), Ty::Top) && !matches!(v.ty, Ty::Top | Ty::Range);
        if general {
            self.note_impure();
            let new = self.part(&v)?;
            self.line(&format!(
                "super_put(&super_globals[{idx}], super_keep({new}, NULL));"
            ));
            if known != Ty::Dyn {
                self.plan.globals.insert(
                    idx,
                    GInfo {
                        ty: Ty::Dyn,
                        cst: None,
                        mirrored_store_seen: true,
                    },
                );
                self.plan.global_changed(idx);
            }
            return Ok(());
        }
        if let Ty::Struct(id) = v.ty
            && !self.plan.boxable(id)
        {
            return self.err("struct global has no boxed mirror");
        }
        let n = self.plan.store_counts.get(&idx).copied().unwrap_or(0);
        let cst = if self.is_module && n == 1 && v.ty.is_scalar() {
            v.cst
        } else {
            None
        };
        let g = self.plan.globals.entry(idx).or_insert(GInfo {
            ty: Ty::Bot,
            cst: None,
            mirrored_store_seen: false,
        });
        let before = (g.ty, g.cst.map(|c| c.lit()));
        let nty = g.ty.join(v.ty);
        g.ty = nty;
        // The single store site is re-lowered every pass and round: the constant survives as
        // long as each visit stores the same one.
        g.cst = match (banned, g.mirrored_store_seen, g.cst) {
            (true, _, _) => None,
            (false, false, _) => cst,
            (false, true, old) if same_cst(old, cst) => old,
            _ => None,
        };
        g.mirrored_store_seen = true;
        let after = (g.ty, g.cst.map(|c| c.lit()));
        if before != after {
            self.plan.global_changed(idx);
        }
        let g = self.plan.globals[&idx].clone();
        if matches!(g.ty, Ty::Top | Ty::Range) {
            return self.err(format!(
                "global `{}` holds conflicting classes ({:?} after {:?})",
                self.plan.interner.resolve(sym),
                v.ty,
                before.0
            ));
        }
        let gname = self.plan.global_name(idx, sym);
        let ty = g.ty;
        if ty == Ty::Unit {
            return Ok(());
        }
        let owns = self.owns(ty);
        if owns {
            self.note_count();
            self.elems_change();
        }
        let new = match ty {
            t if t.is_scalar() => self.conv(&v, t)?,
            // A global outlives the request that sets it.
            Ty::Str if !self.is_module => format!("sup_req_keep_str({})", v.a),
            Ty::Struct(id) if owns && !self.is_module => format!("sup_keep_s{id}({})", v.a),
            _ => self.take(&v),
        };
        if banned {
            let boxed = box_expr_of(ty, &new);
            self.line(&format!("super_put(&super_globals[{idx}], {boxed});"));
            return Ok(());
        }
        let len = format!("{gname}_n");
        let len = ty.is_arr().then_some((len.as_str(), v.b.as_str()));
        let code = self.put_code(&gname, ty, &new, len, owns);
        self.line(&code);
        self.note_functions(ty);
        // Mirror for boxed readers. Numeric arrays share their storage with it; other arrays are
        // copied, so only where boxed code reads them.
        let boxed = match ty {
            Ty::ArrI64 => format!("sup_share_ai({gname}, {gname}_n)"),
            Ty::ArrF64 => format!("sup_share_af({gname}, {gname}_n)"),
            t if t.is_arr() && !self.plan.boxed_reads.contains(&idx) => return Ok(()),
            t if t.is_arr() => {
                let len = format!("{gname}_n");
                self.box_given(&V::arr(t, gname, len, GLOBAL_ROOT + idx))?
            }
            Ty::Struct(id) => format!("super_keep(sup_box_s{id}({gname}), NULL)"),
            Ty::Str => format!("super_str(sup_hold_text({gname}))"),
            t => {
                let boxed = box_expr_of(t, &gname);
                self.line(&format!("super_globals[{idx}] = {boxed};"));
                return Ok(());
            }
        };
        self.line(&format!("super_put(&super_globals[{idx}], {boxed});"));
        Ok(())
    }

    /// One linear pass over the instance's ops with the current merge targets.
    fn run_pass(&mut self) -> Res<()> {
        self.out.clear();
        self.pushed.clear();
        self.lists_in_place.clear();
        self.vars.clear();
        self.bufs.clear();
        self.next_target.clear();
        self.loops.clear();
        self.shares.clear();
        self.serial_notes.clear();
        self.par_next = false;
        self.iter_root.clear();
        self.saw_bot = false;
        self.callees.clear();
        self.dyn_calls.clear();
        self.impure = false;
        self.writes_mem = false;
        self.owners.clear();
        self.owned.clear();
        self.popped.clear();
        self.lent.clear();
        self.param_own_changed = false;
        self.passing = None;
        self.ret_roots.clear();
        self.parallel = false;
        self.counts = false;
        self.has_calls = false;
        self.has_loops = false;
        self.tmp_id = 0;
        self.ret_cur = self.plan.insts[self.inst].ret;
        self.fails = false;
        self.nones = false;
        self.mut_value_params.clear();
        self.param_vars.clear();
        self.vs.clear();
        self.live = true;
        self.st = State::new(self.nslots);
        if self.is_module && self.chunk.drops.top_level {
            return self.err("the module makes values with a `drop` method");
        }
        self.setup_params()?;
        let mut pc = self.start;
        while pc < self.end {
            if self.targets.contains(&pc) {
                self.enter_label(pc)?;
            }
            let at_close = self.loops.last().is_some_and(|f| f.close == pc);
            if !self.live {
                if at_close {
                    self.close_loop()?;
                    pc += 1;
                    continue;
                }
                if matches!(self.chunk.ops[pc], Op::IterBegin)
                    && let Some(t) = iter_next_after(self.chunk, pc)
                    && let Op::IterNext(done) = self.chunk.ops[t]
                {
                    pc = done as usize;
                    continue;
                }
                pc += 1;
                continue;
            }
            if at_close {
                self.close_loop()?;
                pc += 1;
                continue;
            }
            self.pc = pc;
            self.open_store = self.chunk.open_stores.binary_search(&(pc as u32)).is_ok();
            self.step_on(pc)?;
            pc += 1;
        }
        if self.targets.contains(&self.end) {
            self.enter_label(self.end)?;
        }
        if self.live {
            if !self.loops.is_empty() {
                return self.err("unterminated loop at end of function");
            }
            self.do_return(self.end)?;
        }
        self.mark_shared();
        Ok(())
    }

    /// The op at `pc`, and what belongs to every op.
    fn step_on(&mut self, pc: usize) -> Res<()> {
        self.step(pc)?;
        if self.live
            && let Some(top) = self.vs.last().map(|v| v.ty)
        {
            // An end that several branches share is here once for each of them.
            let holds = self.plan.holds_arr(top);
            let known = self.pushed.entry(pc).or_insert(top);
            if holds {
                *known = top;
            }
        }
        self.apply_marks(pc)?;
        if self.live {
            self.flush();
        }
        Ok(())
    }

    /// The ops from `pc` to a `Return` if all that happens there is that the value on the stack is
    /// returned. A branch that ends this way returns by itself: what the other ones give does not
    /// make its value a general one.
    fn way_to_return(&self, mut pc: usize) -> Option<Vec<usize>> {
        if self.is_module || !self.loops.is_empty() {
            return None;
        }
        let mut way = Vec::new();
        while way.len() < 8 {
            match self.chunk.ops.get(pc)? {
                Op::Return => {
                    way.push(pc);
                    return Some(way);
                }
                Op::Jump(t) if *t as usize > pc => pc = *t as usize,
                Op::Nop => pc += 1,
                Op::StoreLocal(s) if !self.is_mut_param_slot(*s as usize) => {
                    way.push(pc);
                    pc += 1;
                }
                Op::LoadLocal(_) | Op::Pop => {
                    way.push(pc);
                    pc += 1;
                }
                _ => return None,
            }
        }
        None
    }

    fn setup_params(&mut self) -> Res<()> {
        let params = self.plan.insts[self.inst].params.clone();
        let mut sig: Vec<String> = Vec::new();
        for (i, ty) in params.iter().enumerate() {
            let is_mut = self.mut_param.get(i).copied().unwrap_or(false);
            self.st.locals[i] = *ty;
            let base = format!("l{i}");
            match *ty {
                Ty::Unit => {}
                t if t.is_scalar()
                    || matches!(t, Ty::Str | Ty::Dyn | Ty::Opt(_))
                    || t.is_struct() =>
                {
                    let (n, _) = names(&base, t);
                    if is_mut {
                        // Always shadow-copy `@` value params (`Body`, `World2D`, scalars).
                        // Pointer-aliasing flat structs as `(*mN)` regresses physics resolve
                        // under Protocol/quiet (~73ms vs ~57ms) despite looking cheaper in C.
                        // The value moves in here and back out before every return.
                        sig.push(format!("{}*restrict m{i}", t.cty()));
                        let (vn, _) = self.declare_pair(&base, t);
                        self.mut_value_params.push((i, t));
                        let deref = format!("*m{i}");
                        self.line(&format!("{vn} = {deref};"));
                        self.rewritten(&vn);
                        if self.owns(t) {
                            self.st.held.insert(vn, t);
                        }
                    } else {
                        sig.push(format!("{}{n}", t.cty()));
                        self.param_vars.insert(n);
                    }
                }
                t if t.is_arr() && self.is_replaced(i) => {
                    sig.push(format!("{}*restrict m{i}", t.cty()));
                    sig.push(format!("int64_t *restrict m{i}_n"));
                    let (n, len, cap) = self.declare_arr_vars(&base, t);
                    self.mut_value_params.push((i, t));
                    let spare = format!("sup_spare({n}, {len}, sizeof({}))", t.c_elem());
                    self.line(&format!("{n} = *m{i}; {len} = *m{i}_n; {cap} = {spare};"));
                    for var in [&n, &len, &cap] {
                        self.note_write_var(var);
                    }
                    self.writes_mem = true;
                    self.note_count();
                    self.st.lroot[i] = UNKNOWN_ROOT;
                    self.st.held.insert(n, t);
                }
                t if t.is_arr() => {
                    let (n, len) = names(&base, t);
                    // Always `restrict`: Super's ownership / borrow model proves these
                    // pointers are disjoint from other params, which unlocks SROA +
                    // vectorization in GCC/Clang.
                    sig.push(format!("{}restrict {n}", t.cty()));
                    sig.push(format!("int64_t {len}"));
                    self.param_vars.insert(n.clone());
                    self.param_vars.insert(len.clone());
                    self.st.lroot[i] = i as u32 + 1;
                    // Borrowed storage: no spare capacity (a push must copy).
                    let cap = cap_name(&n);
                    self.declare(&cap, "int64_t ", "0");
                    self.line(&format!("{cap} = {len};"));
                }
                t => return self.err(format!("parameter class {t:?}")),
            }
            // The caller keeps its hold on by-value arguments, except for those that the function
            // takes over; a body that replaces one has its own.
            if !is_mut && self.fi.is_some_and(|fi| self.plan.takes_over(fi, i, *ty)) {
                let (n, _) = names(&base, *ty);
                self.note_count();
                self.owners.insert(n.clone(), *ty);
                self.rewritten(&n);
                self.st.held.insert(n, *ty);
            } else if !is_mut && !self.is_replaced(i) && self.param_own.contains(&(i as u16)) {
                let (n, _) = names(&base, *ty);
                self.note_count();
                self.owners.insert(n.clone(), *ty);
                let own = self.hold_expr(*ty, &n);
                self.assign(&n, &own);
                self.rewritten(&n);
                self.st.held.insert(n, *ty);
            }
        }
        for p in self.marks.into_iter().flat_map(|m| &m.share_params) {
            if (*p as usize) < params.len() {
                let v = self.load_local(*p)?;
                if self.own_in_place(self.start, *p, &v) {
                    continue;
                }
                if let Some(copy) = self.own_copy(self.start, &v, true)? {
                    self.store_local(*p, copy)?;
                    self.flush();
                }
            }
        }
        // Array results come back through a length out-parameter.
        if self.plan.insts[self.inst].ret.is_arr() {
            sig.push("int64_t *restrict ret_len".to_string());
        }
        self.plan.insts[self.inst].sig_params = sig.join(", ");
        Ok(())
    }

    /// Mark the loops that threads share, the outermost of nested ones, in the output.
    fn mark_shared(&mut self) {
        let heads: Vec<usize> = self.shares.keys().copied().collect();
        for h in heads {
            let (shared, mut parent) = self.shares[&h].clone();
            let (mut text, mut open, mut close) = (String::new(), String::new(), String::new());
            if let Some(p) = shared {
                let mut suppressed = false;
                while let Some(ph) = parent {
                    match self.shares.get(&ph) {
                        Some((Some(_), _)) => {
                            suppressed = true;
                            break;
                        }
                        Some((None, pp)) => parent = *pp,
                        None => break,
                    }
                }
                if !suppressed {
                    let indent = "    ";
                    text = format!("{MARK} {}\n", p.sums.join(" "));
                    self.parallel |= p.counts;
                    // Each iteration has its own variables and leaves them empty.
                    for (name, ty) in &p.own {
                        let _ = writeln!(open, "{indent}  {}{name} = {};", ty.cty(), ty.zero());
                        let drop = self.drop_code(*ty, name, &format!("{name}_n"));
                        let _ = writeln!(close, "{indent}  {drop}");
                    }
                }
            } else if let Some(reason) = self.serial_notes.get(&h) {
                text = format!("    /* par: sequential — {reason} */\n");
            }
            for (marker, text) in [("MARK", text), ("OPEN", open), ("CLOSE", close)] {
                self.out = self.out.replace(&format!("/*@{marker}{h}@*/\n"), &text);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Free helpers
// ---------------------------------------------------------------------------------------

/// Drop `L_n:;` lines no `goto L_n;` refers to (structured loops consume most branch targets).
fn strip_unused_labels(body: &str) -> String {
    let used: HashSet<&str> = body
        .match_indices("goto L_")
        .filter_map(|(i, m)| {
            let rest = &body[i + m.len() - 2..];
            rest.find(';').map(|end| &rest[..end])
        })
        .collect();
    let mut out = String::with_capacity(body.len());
    for line in body.split_inclusive('\n') {
        let label = line.trim().strip_suffix(":;");
        if label.is_some_and(|l| l.starts_with("L_") && !used.contains(l)) {
            continue;
        }
        out.push_str(line);
    }
    out
}

fn struct_c_name(id: u32) -> String {
    format!("sup_s{id}_t")
}

/// C member for Super field `name` (C keywords gain a trailing `_`, like the ABI typedefs).
fn c_member(name: &str) -> String {
    crate::c_keywords::c_ident(name)
}

fn len_member(member: &str) -> String {
    format!("{member}__n")
}

fn names(base: &str, ty: Ty) -> (String, String) {
    match ty {
        Ty::Range => (format!("{base}_rlo"), format!("{base}_rhi")),
        Ty::Struct(id) => (format!("{base}_S{id}"), String::new()),
        Ty::Opt(part) => (format!("{base}_{}", part.name()), String::new()),
        Ty::ArrStruct(id) => (format!("{base}_aS{id}"), format!("{base}_aS{id}_n")),
        t if t.is_arr() => (
            format!("{base}_{}", t.suffix()),
            format!("{base}_{}_n", t.suffix()),
        ),
        t => (format!("{base}_{}", t.suffix()), String::new()),
    }
}

/// Capacity variable that accompanies the array pointer variable `ptr`.
fn cap_name(ptr: &str) -> String {
    format!("{ptr}_c")
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The boxed form of a list of class `ty`. Lists of 64-bit numbers share their storage with it
/// until one side writes; others are copied.
fn box_list(ty: Ty, list: &str, len: &str) -> String {
    let make = match ty {
        Ty::Bytes(_) => "super_bytes".to_string(),
        Ty::ArrF64 => "sup_box_af".to_string(),
        Ty::ArrStr => "sup_box_astr".to_string(),
        Ty::ArrBool => "sup_box_ab".to_string(),
        Ty::ArrN(num) => format!("sup_box_{}", list_name(num)),
        Ty::ArrAI | Ty::ArrEmpties => "sup_box_aai".to_string(),
        Ty::ArrAF => "sup_box_aaf".to_string(),
        Ty::ArrRows(num) => format!("{}_box", rows_name(num)),
        Ty::ArrStruct(id) => format!("sup_box_as{id}"),
        _ => "sup_box_ai".to_string(),
    };
    format!("{make}({list}, {len})")
}

fn box_expr_of(ty: Ty, e: &str) -> String {
    match ty {
        Ty::I64 => format!("super_int({e})"),
        Ty::F64 => format!("super_float({e})"),
        Ty::Bool => format!("super_bool({e})"),
        Ty::Str => format!("super_str({e})"),
        _ => "SUPER_NULL".to_string(),
    }
}

fn fn_boxed_name(chunk: &Chunk, interner: &Interner, fi: usize) -> String {
    crate::c_emit::function_c_name(chunk, interner, fi)
}

fn inst_c_name(inst: &Inst, id: usize) -> String {
    format!("super_u_{}_{id}", inst.name)
}

/// Pull `cty` for parameter `name` out of a comma-separated C parameter list.
fn param_cty_from_sig(sig: &str, name: &str) -> Option<String> {
    for part in sig.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        // `const char *s`: the star belongs to the type.
        let part = part.replace('*', " * ");
        let mut toks = part.split_whitespace().collect::<Vec<_>>();
        if toks.last().copied() != Some(name) {
            continue;
        }
        toks.pop();
        // Drop `restrict` from the stored field type (frame field is a plain value / pointer).
        toks.retain(|t| *t != "restrict");
        if toks.is_empty() {
            return None;
        }
        let mut cty = toks.join(" ");
        cty.push(' ');
        return Some(cty);
    }
    None
}

/// `[start, end)` op range of function `fi`.
pub(super) fn fn_range(chunk: &Chunk, fi: usize) -> (usize, usize) {
    let start = chunk.functions[fi].entry as usize;
    let end = chunk
        .functions
        .iter()
        .map(|of| of.entry as usize)
        .filter(|&e| e > start)
        .min()
        .unwrap_or_else(|| match chunk.ops.first() {
            Some(Op::Jump(t)) if (*t as usize) > start => *t as usize,
            _ => chunk.ops.len(),
        });
    let end = match chunk.ops.first() {
        Some(Op::Jump(t)) if (*t as usize) > start && (*t as usize) < end => *t as usize,
        _ => end,
    };
    (start, end)
}

/// `[start, end)` op range of the module's top-level code.
pub(super) fn module_range(chunk: &Chunk) -> (usize, usize) {
    let start = match chunk.ops.first() {
        Some(Op::Jump(t)) => (*t as usize).min(chunk.ops.len()),
        _ => 0,
    };
    (start, chunk.ops.len())
}

/// The `IterNext` that heads the loop opened by the `IterBegin` at `pc`. The optimizer may
/// hoist loop-invariant straight-line ops between the two; anything that branches or touches
/// iterator state in between means the loop is not in structured form.
fn iter_next_after(chunk: &Chunk, pc: usize) -> Option<usize> {
    let mut t = pc + 1;
    loop {
        match chunk.ops.get(t)? {
            Op::IterNext(_) => return Some(t),
            Op::Jump(_)
            | Op::JumpIfFalse(_)
            | Op::JumpIfTrue(_)
            | Op::JumpIfLt(_)
            | Op::JumpIfGe(_)
            | Op::JumpIfEq(_)
            | Op::JumpIfNe(_)
            | Op::LoopStep { .. }
            | Op::IterBegin
            | Op::IterPop
            | Op::Return
            | Op::Panic
            | Op::Halt => return None,
            _ => t += 1,
        }
    }
}

fn successors(chunk: &Chunk, pc: usize) -> Vec<usize> {
    match &chunk.ops[pc] {
        Op::Jump(t) => vec![*t as usize],
        Op::JumpIfFalse(t)
        | Op::JumpIfTrue(t)
        | Op::JumpIfLt(t)
        | Op::JumpIfGe(t)
        | Op::JumpIfEq(t)
        | Op::JumpIfNe(t)
        | Op::IterNext(t) => vec![*t as usize, pc + 1],
        Op::LoopStep { body, .. } => vec![*body as usize, pc + 1],
        Op::Return | Op::Halt | Op::Panic => vec![],
        _ => vec![pc + 1],
    }
}

/// `LoadLocal(s)` at `pc` opens `x = x + e₁ + e₂ …` when the loaded value stays the left
/// operand of each `Add` that consumes it and the sum goes straight back to `s`, with no
/// branch, join point, other access to `s`, or op beyond plain loads / arithmetic / calls in
/// between. An interpolation's leading `"" +` is transparent. Returns the `StoreLocal` pc.
fn append_run(chunk: &Chunk, targets: &HashSet<usize>, pc: usize, end: usize) -> Option<usize> {
    let Op::LoadLocal(s) = chunk.ops[pc] else {
        return None;
    };
    let empty_prefix = pc > 0
        && matches!(chunk.ops[pc - 1], Op::LoadConst(c)
            if matches!(chunk.consts.get(c as usize), Some(Value::Str(t)) if t.is_empty()));
    // `adds`: `out = out + …`. `grows`: `out = push_ascii(out, …)` / other host builders that
    // take `out` as arg0 and store back — same owned-buffer opportunity.
    let (mut depth, mut adds, mut grows) = (1i32, 0usize, 0usize);
    for q in pc + 1..end.min(pc + 256) {
        if targets.contains(&q) {
            return None;
        }
        let (pops, pushes) = match &chunk.ops[q] {
            Op::StoreLocal(d) if *d == s => {
                return (depth == 1 && (adds > 0 || grows > 0)).then_some(q);
            }
            Op::Add if q == pc + 1 && empty_prefix => continue,
            Op::Add if depth == 2 => {
                adds += 1;
                depth = 1;
                continue;
            }
            // The grown text itself is tested, and stays where it is.
            Op::Hold(Held::Str, _) if depth == 1 => continue,
            Op::LoadLocal(d) if *d == s => return None,
            Op::LoadConst(_) | Op::LoadLocal(_) | Op::LoadGlobal(_) => (0, 1),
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
            | Op::BitAnd
            | Op::BitOr
            | Op::BitXor
            | Op::Shl
            | Op::Shr
            | Op::UShr
            | Op::IndexGet => (2, 1),
            Op::Neg
            | Op::ToFloat
            | Op::Hold(..)
            | Op::Not
            | Op::BitNot
            | Op::AddImm(_)
            | Op::SubImm(_)
            | Op::MulImm(_)
            | Op::GetField(_) => (1, 1),
            // `CallMut` has the same stack effect as `Call`; writebacks touch `@` receivers, not
            // the append local, so `out = out + f(@self, …)` still grows `out` in place.
            // When arity equals depth, `s` is still arg0 (`out = push_ascii(out, code)`): treat
            // like `Add` — consume args and leave the grown value (depth 1). The generic
            // `depth - pops < 1` check below would reject this case (pops == depth).
            Op::Call(_, n) | Op::CallHost(_, n) | Op::CallMut(_, n, _)
                if depth == i32::from(*n) =>
            {
                grows += 1;
                depth = 1;
                continue;
            }
            Op::Call(_, n) | Op::CallHost(_, n) | Op::CallMut(_, n, _) => (i32::from(*n), 1),
            _ => return None,
        };
        if depth - pops < 1 {
            return None;
        }
        depth += pushes - pops;
    }
    None
}

/// Does function `fi` do nothing with its `@` parameter `param` but lend it to functions that
/// say it is a list of `num`? Then no other number ever gets into it.
fn only_lends(
    chunk: &Chunk,
    interner: &Interner,
    fi: usize,
    param: u16,
    num: Num,
    depth: usize,
) -> bool {
    let Some(depth) = depth.checked_sub(1) else {
        return false;
    };
    let (start, end) = fn_range(chunk, fi);
    // Every use is an argument of such a call: behind a test, or for a function that lends it on.
    let (mut open, mut lent_on) = (0usize, 0usize);
    for pc in start..end {
        if op_reads(chunk, pc) == Some(param) {
            let tested = matches!(
                chunk.ops.get(pc..pc + 4),
                Some([Op::LoadLocal(_), Op::LoadConst(_), Op::LoadConst(_), Op::CallHost(name, 3)])
                    if interner.resolve(*name) == "__fits"
            );
            open += usize::from(!tested);
        }
        if !op_writes(chunk, pc).contains(&param) {
            continue;
        }
        let Op::CallMut(to, _, wb) = chunk.ops[pc] else {
            return false;
        };
        let back = chunk.mut_writebacks.get(wb as usize);
        for (_, taken) in back.into_iter().flatten().filter(|(s, _)| *s == param) {
            let to = to as usize;
            match chunk.functions[to].param_tags.get(*taken as usize) {
                Some(CTag::ArrNum(declared)) if *declared == num => {}
                Some(CTag::Dyn) if only_lends(chunk, interner, to, *taken, num, depth) => {
                    lent_on += 1;
                }
                _ => return false,
            }
        }
    }
    open == lent_on
}

fn op_writes(chunk: &Chunk, pc: usize) -> Vec<u16> {
    match &chunk.ops[pc] {
        Op::StoreLocal(s) => vec![*s],
        Op::Move(d, _) => vec![*d],
        Op::CallMut(_, _, wb) => chunk
            .mut_writebacks
            .get(*wb as usize)
            .map(|l| l.iter().map(|(s, _)| *s).collect())
            .unwrap_or_default(),
        _ => vec![],
    }
}

fn op_reads(chunk: &Chunk, pc: usize) -> Option<u16> {
    match &chunk.ops[pc] {
        Op::LoadLocal(s) => Some(*s),
        Op::Move(_, s) => Some(*s),
        Op::LoopStep { counter, .. } => Some(*counter),
        _ => None,
    }
}

/// Slots that may be read before being (re)defined within one iteration of `[lo, hi)`.
fn exposed_reads(chunk: &Chunk, lo: usize, hi: usize, nslots: usize) -> HashSet<u16> {
    let mut exposed = HashSet::new();
    if lo >= hi {
        return exposed;
    }
    let n = hi - lo;
    let mut ins: Vec<Option<Vec<bool>>> = vec![None; n];
    ins[0] = Some(vec![false; nslots]);
    let mut work = vec![lo];
    while let Some(pc) = work.pop() {
        let Some(cur) = ins[pc - lo].clone() else {
            continue;
        };
        let mut out = cur;
        for w in op_writes(chunk, pc) {
            if let Some(b) = out.get_mut(w as usize) {
                *b = true;
            }
        }
        for s in successors(chunk, pc) {
            if s < lo || s >= hi {
                continue;
            }
            let slot = &mut ins[s - lo];
            match slot {
                None => {
                    *slot = Some(out.clone());
                    work.push(s);
                }
                Some(prev) => {
                    let mut changed = false;
                    for i in 0..nslots {
                        if prev[i] && !out[i] {
                            prev[i] = false;
                            changed = true;
                        }
                    }
                    if changed {
                        work.push(s);
                    }
                }
            }
        }
    }
    for pc in lo..hi {
        if let (Some(r), Some(state)) = (op_reads(chunk, pc), &ins[pc - lo])
            && !state.get(r as usize).copied().unwrap_or(false)
        {
            exposed.insert(r);
        }
    }
    exposed
}

/// Is `slot` possibly read after `from` before being redefined (reachability scan)?
fn slot_live_after(chunk: &Chunk, from: usize, slot: u16, limit: usize, _nslots: usize) -> bool {
    let mut seen = HashSet::new();
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc >= limit || pc >= chunk.ops.len() || !seen.insert(pc) {
            continue;
        }
        if op_reads(chunk, pc) == Some(slot) {
            return true;
        }
        if op_writes(chunk, pc).contains(&slot) {
            continue;
        }
        work.extend(successors(chunk, pc));
    }
    false
}

// ---------------------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------------------

/// Result of whole-program planning, consumed by [`super::emit_c_module`].
pub(super) struct Planned {
    /// `typedef struct sup_s{id}_t` for every unboxed value struct (precedes `decls`).
    pub types: String,
    /// Typed global declarations + forward declarations of unboxed instances.
    pub decls: String,
    /// Definitions of reachable unboxed instances.
    pub defs: String,
    /// `Some(wrapper)` when module top-level code was lowered to unboxed C.
    pub module_wrapper: Option<String>,
    /// Functions that still need a boxed (`SuperVal`) body.
    pub dyn_fns: Vec<usize>,
    /// Human-readable reasons for each boxed fallback (`/* … */` banner lines).
    pub notes: Vec<String>,
    /// Threads share the rounds of a loop.
    pub shares: bool,
    /// Several threads count holders.
    pub parallel: bool,
    /// What the general body of a function starts with to run typed.
    pub entries: HashMap<usize, String>,
}

/// `last` says that nothing new is expected: then no state of an earlier time is used.
fn lower_inst(plan: &mut Plan<'_>, id: usize, last: bool) -> Res<Lowered> {
    let states = std::mem::take(&mut plan.insts[id].states);
    if !last
        && !states.is_empty()
        && let Ok(lowered) = lower_as_known(plan, id, states)
    {
        return Ok(lowered);
    }
    loop {
        let known = plan.insts[id].replaced.len();
        let lowered = lower_as_known(plan, id, HashMap::new());
        if lowered.is_ok() || plan.insts[id].replaced.len() == known {
            return lowered;
        }
    }
}

fn lower_as_known(plan: &mut Plan<'_>, id: usize, states: HashMap<usize, State>) -> Res<Lowered> {
    let mut lw = Lw::new(plan, id);
    lw.target_state = states;
    let mut passes = 0;
    loop {
        passes += 1;
        if passes > MAX_PASSES {
            return Err("flow analysis did not converge".into());
        }
        lw.run_pass()?;
        // Merge this pass's arrivals into the persistent targets (monotone widening).
        let mut changed = false;
        for (k, nxt) in std::mem::take(&mut lw.next_target) {
            match lw.target_state.get(&k) {
                Some(prev) => {
                    let read = |i| slot_live_after(lw.chunk, k, i as u16, lw.end, lw.nslots);
                    let j = prev.join(
                        &nxt,
                        read,
                        top_is_dropped(lw.chunk, &lw.plan.unused_results, k),
                    )?;
                    if !j.same(prev) {
                        lw.target_state.insert(k, j);
                        changed = true;
                    }
                }
                None => {
                    lw.target_state.insert(k, nxt);
                    changed = true;
                }
            }
        }
        if !changed && !lw.param_own_changed {
            break;
        }
    }
    // What an earlier pass kept in a variable that this one has no use for is released all the
    // same: it holds nothing.
    let mut held = Holders::default();
    for state in lw.target_state.values() {
        held.add(&state.held);
    }
    for (name, ty) in held.iter() {
        let base = name.split('_').next().unwrap_or_default();
        if !lw.vars.contains_key(name) && lw.out.contains(name) && names(base, ty).0 == name {
            lw.declare_pair(base, ty);
        }
    }
    let leaf_pure = !lw.has_calls
        && !lw.counts
        && !lw.has_loops
        && !lw.impure
        && !lw.writes_mem
        && lw.vars.keys().all(|n| !n.contains("_a"))
        && lw.plan.insts[id].params.iter().all(|p| p.is_scalar())
        && lw.ret_cur.is_scalar();
    let ret = lw.ret_cur;
    let mut decls = String::new();
    for (n, (cty, init)) in &lw.vars {
        if lw.param_vars.contains(n) {
            continue;
        }
        let _ = writeln!(decls, "    {cty}{n} = {init};");
    }
    for (n, (cty, len)) in &lw.bufs {
        let _ = writeln!(
            decls,
            "    struct {{ alignas(64) char pad[64 - sizeof(SupHead)]; SupHead head; {cty} v[{len}]; }} {n}_mem; \
             {n}_mem.head = (SupHead){{ -1, 0 }}; {cty} *const {n} = {n}_mem.v;"
        );
    }
    let mut body = strip_unused_labels(&std::mem::take(&mut lw.out));
    if body.contains(FAIL_RET) {
        body = body.replace(FAIL_RET, &absent_return(ret));
    }
    let exit_super_val = lw.plan.insts[id].exit_super_val;
    lw.plan.insts[id].states = std::mem::take(&mut lw.target_state);
    Ok(Lowered {
        body,
        decls,
        prologue: String::new(),
        ret,
        callees: std::mem::take(&mut lw.callees),
        dyn_calls: std::mem::take(&mut lw.dyn_calls),
        saw_bot: lw.saw_bot,
        impure: lw.impure,
        writes_mem: lw.writes_mem,
        counts: lw.counts,
        returns_param: match lw.ret_roots.first() {
            Some(&root) if lw.ret_roots.len() == 1 && (1..=lw.nparams()).contains(&root) => {
                Some(root as usize - 1)
            }
            _ => None,
        },
        parallel: lw.parallel,
        leaf_pure,
        has_loops: lw.has_loops,
        nops: lw.end - lw.start,
        param_vars: std::mem::take(&mut lw.param_vars),
        sig_params: lw.plan.insts[id].sig_params.clone(),
        exit_super_val,
        fails: lw.fails,
        nones: lw.nones,
        pushed: std::mem::take(&mut lw.pushed),
        lists_in_place: std::mem::take(&mut lw.lists_in_place),
    })
}

/// Unresolved instances to box first: those whose unresolved callees all lead back to them
/// (leaves and bottom call cycles). Callers that were only waiting on such a callee are left
/// alone so the next round can retry them with a boxed call.
fn unresolved_bottom(plan: &Plan<'_>) -> Vec<usize> {
    let open: Vec<usize> = (0..plan.insts.len())
        .filter(|&k| plan.insts[k].failed.is_none() && plan.insts[k].saw_bot)
        .collect();
    let set: HashSet<usize> = open.iter().copied().collect();
    let reach = |k: usize| -> HashSet<usize> {
        let mut seen = HashSet::new();
        let mut work: Vec<usize> = plan.insts[k].callees.iter().copied().collect();
        while let Some(j) = work.pop() {
            if set.contains(&j) && seen.insert(j) {
                work.extend(plan.insts[j].callees.iter().copied());
            }
        }
        seen
    };
    let reaches: HashMap<usize, HashSet<usize>> = open.iter().map(|&k| (k, reach(k))).collect();
    open.iter()
        .copied()
        .filter(|k| reaches[k].iter().all(|j| j == k || reaches[j].contains(k)))
        .collect()
}

/// Run the monomorphization fixpoint rooted at module code and at `entered`, the functions that
/// general code enters; returns `false` when the module itself cannot be unboxed.
fn fixpoint(plan: &mut Plan<'_>, entered: &BTreeSet<usize>) -> bool {
    let root = 0;
    if plan.insts.is_empty() {
        plan.add_inst(None, vec![]);
    }
    if plan.entries.is_empty() {
        for &fi in entered {
            let tags = &plan.chunk.functions[fi].param_tags;
            let params: Vec<Ty> = tags.iter().filter_map(|tag| Ty::from_tag(*tag)).collect();
            let entry = plan.request(fi, &params);
            plan.entries.extend(entry);
        }
    }
    let mut rounds = 0;
    // Only what may have changed is lowered again, and everything once more at the end.
    let mut all = false;
    loop {
        rounds += 1;
        if rounds > MAX_ROUNDS {
            plan.insts[root].failed = Some("monomorphization did not converge".into());
            plan.entries.clear();
            return false;
        }
        plan.changed = false;
        // A function that another one calls is there after it, and comes first here.
        let mut next = plan.insts.len();
        let mut times = (plan.clock.now, plan.struct_times());
        while let Some(i) = next.checked_sub(1) {
            next = i;
            if times.0 != plan.clock.now {
                times = (plan.clock.now, plan.struct_times());
            }
            let inst = &plan.insts[i];
            let fresh = !all && inst.lowered_at > 0 && !plan.is_outdated(inst, &times.1);
            if inst.failed.is_some() || fresh {
                continue;
            }
            let known = plan.insts.len();
            plan.clock.now += 1;
            let now = plan.clock.now;
            let lowered = lower_inst(plan, i, all);
            let inst = &mut plan.insts[i];
            inst.lowered_at = now;
            inst.needs = std::mem::take(&mut plan.needs);
            inst.needs.insts.insert(i);
            let params = inst.params.iter().filter_map(|ty| ty.struct_id());
            inst.needs.structs.extend(params);
            match lowered {
                Err(e) => {
                    plan.insts[i].failed = Some(e);
                    plan.inst_changed(i);
                }
                Ok(l) => {
                    let inst = &mut plan.insts[i];
                    let (nret, none) = ret_join(inst.ret, l.ret, inst.fi.is_some());
                    let nones = inst.nones || l.nones || none;
                    let fails = inst.fails || l.fails;
                    let mut ch = nret != inst.ret || nones != inst.nones || fails != inst.fails;
                    inst.ret = nret;
                    inst.nones = nones;
                    inst.fails = fails;
                    let (ni, nw, nc) = (
                        inst.impure || l.impure,
                        inst.writes_mem || l.writes_mem,
                        inst.counts || l.counts,
                    );
                    ch |= (ni, nw, nc) != (inst.impure, inst.writes_mem, inst.counts);
                    inst.impure = ni;
                    inst.writes_mem = nw;
                    inst.counts = nc;
                    inst.parallel = l.parallel;
                    ch |= inst.callees != l.callees || inst.returns_param != l.returns_param;
                    inst.returns_param = l.returns_param;
                    inst.body = l.body;
                    inst.decls = l.decls;
                    inst.prologue = l.prologue;
                    inst.callees = l.callees;
                    inst.dyn_calls = l.dyn_calls;
                    inst.saw_bot = l.saw_bot;
                    inst.leaf_pure = l.leaf_pure;
                    inst.has_loops = l.has_loops;
                    inst.nops = l.nops;
                    inst.param_vars = l.param_vars;
                    inst.sig_params = l.sig_params;
                    inst.pushed = l.pushed;
                    inst.lists_in_place = l.lists_in_place;
                    ch |= l.exit_super_val && !inst.exit_super_val;
                    inst.exit_super_val |= l.exit_super_val;
                    // Effects propagate through unboxed callees.
                    let effects = |inst: &Inst| [inst.impure, inst.writes_mem, inst.counts];
                    let mut all = effects(&plan.insts[i]);
                    for c in &plan.insts[i].callees {
                        for (all, one) in all.iter_mut().zip(effects(&plan.insts[*c])) {
                            *all |= one;
                        }
                    }
                    let inst = &mut plan.insts[i];
                    ch |= all != effects(inst);
                    [inst.impure, inst.writes_mem, inst.counts] = all;
                    if ch {
                        plan.inst_changed(i);
                    }
                }
            }
            if plan.insts[i].failed.is_some() && i == root && plan.entries.is_empty() {
                return false;
            }
            if plan.insts.len() > known {
                next = plan.insts.len();
            }
        }
        if plan.changed {
            all = false;
            continue;
        }
        // Stable: unresolved ("Bot") flows or callee classes still unknown ⇒ boxed fallback.
        // First retry once with reads of never-widened `[]` arrays resolved to `null`.
        if !plan.empty_reads_zero
            && plan
                .insts
                .iter()
                .any(|inst| inst.failed.is_none() && inst.saw_bot)
        {
            plan.empty_reads_zero = true;
            for inst in plan.insts.iter_mut().filter(|inst| inst.saw_bot) {
                inst.lowered_at = 0;
            }
            continue;
        }
        let doomed = unresolved_bottom(plan);
        if !doomed.is_empty() {
            for k in doomed {
                let inst = &mut plan.insts[k];
                if inst.general_lists || inst.fi.is_none() {
                    inst.failed = Some("unresolved value class (never assigned)".into());
                } else {
                    // Results and lists that nothing tells the class of are general values.
                    inst.general_lists = true;
                    inst.states.clear();
                    if inst.ret == Ty::Bot {
                        inst.ret = Ty::Dyn;
                    }
                }
                plan.inst_changed(k);
            }
            continue;
        }
        // Functions that never return keep `ret = Bot`: treat as unit.
        let mut fixed = false;
        for k in 0..plan.insts.len() {
            if plan.insts[k].failed.is_none() && plan.insts[k].ret == Ty::Bot {
                plan.insts[k].ret = Ty::Unit;
                plan.inst_changed(k);
                fixed = true;
            }
        }
        if fixed {
            continue;
        }
        // Without the marks of the owners this is not the last attempt.
        if !all && plan.owners.is_some() {
            all = true;
            continue;
        }
        break;
    }
    plan.insts[root].failed.is_none()
}

/// The instances that run when those in `work` do.
fn reachable(plan: &Plan<'_>, mut work: Vec<usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    while let Some(i) = work.pop() {
        if plan.insts[i].failed.is_some() || !seen.insert(i) {
            continue;
        }
        work.extend(plan.insts[i].callees.iter().copied());
    }
    seen.into_iter().collect()
}

/// Functions reachable (through any call edge) from `seeds`, in ascending index order.
fn call_closure(chunk: &Chunk, seeds: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut set = BTreeSet::new();
    let mut work: Vec<usize> = seeds.iter().copied().collect();
    while let Some(fi) = work.pop() {
        if fi >= chunk.functions.len() || !set.insert(fi) {
            continue;
        }
        let (s, e) = fn_range(chunk, fi);
        for pc in s..e.min(chunk.ops.len()) {
            match &chunk.ops[pc] {
                Op::Call(f, _)
                | Op::CallMut(f, _, _)
                | Op::Spawn(f)
                | Op::MakeFn(f)
                | Op::MakeClosure(f, _) => work.push(*f as usize),
                _ => {}
            }
        }
    }
    set
}

/// Functions among `boxed` that can run typed when general code calls them: their signature names
/// every class, and they and what they call only compute.
fn enterable(chunk: &Chunk, boxed: &BTreeSet<usize>) -> BTreeSet<usize> {
    let computes = |fi: usize| {
        let (s, e) = fn_range(chunk, fi);
        chunk.ops[s..e.min(chunk.ops.len())].iter().all(|op| {
            !matches!(
                op,
                Op::LoadGlobal(_)
                    | Op::StoreGlobal(_)
                    | Op::Spawn(_)
                    | Op::MakeFn(_)
                    | Op::MakeClosure(..)
                    | Op::CallValue(_)
                    | Op::MakeMap(_)
                    | Op::MakeStruct(..)
                    | Op::MakeSum { .. }
            )
        })
    };
    let plain: BTreeSet<usize> = boxed.iter().copied().filter(|&fi| computes(fi)).collect();
    let named = |tag: CTag| !matches!(tag, CTag::Dyn | CTag::Unit);
    plain
        .iter()
        .copied()
        .filter(|&fi| {
            let f = &chunk.functions[fi];
            !f.mut_params.contains(&true)
                && f.param_tags.len() == f.arity as usize
                && f.param_tags.iter().copied().all(named)
                && named(f.ret_tag)
                && f.ret_tag != CTag::Str
                && call_closure(chunk, &BTreeSet::from([fi])).is_subset(&plain)
        })
        .collect()
}

/// Whether general code gains by entering instance `id`: it stays typed all the way, and it
/// repeats something.
fn worth_entering(plan: &Plan<'_>, id: usize) -> bool {
    let entry = &plan.insts[id];
    let Some(fi) = entry.fi.filter(|_| entry.failed.is_none()) else {
        return false;
    };
    let runs = reachable(plan, vec![id]);
    let insts = || runs.iter().map(|&i| &plan.insts[i]);
    Ty::from_tag(plan.chunk.functions[fi].ret_tag) == Some(entry.ret)
        && insts().all(|i| !i.fails && !i.nones && !i.saw_bot && i.dyn_calls.is_empty())
        && insts().any(|i| i.has_loops || i.callees.contains(&id) || goes_back(plan.chunk, i.fi))
}

/// Whether the code of the function has a jump to an earlier place: `while` and `loop`.
fn goes_back(chunk: &Chunk, fi: Option<usize>) -> bool {
    let Some(from) = fi.map(|fi| chunk.functions[fi].entry as usize) else {
        return false;
    };
    let others = chunk.functions.iter().map(|f| f.entry as usize);
    let end = others.filter(|entry| *entry > from).min();
    let end = end.unwrap_or(chunk.ops.len());
    (from..end).any(|pc| {
        successors(chunk, pc)
            .iter()
            .any(|to| (from..pc).contains(to))
    })
}

/// The start of the general body of `inst`: with arguments of the declared classes the typed
/// instance does the work.
fn enter_typed(plan: &Plan<'_>, id: usize) -> Option<(usize, String)> {
    let inst = &plan.insts[id];
    let fi = inst.fi?;
    let mut tests = vec![format!("nargs == {}", inst.params.len())];
    let mut given = Vec::new();
    for (i, ty) in inst.params.iter().enumerate() {
        let (tag, member) = match ty {
            Ty::I64 => ("INT", "i"),
            Ty::F64 => ("FLOAT", "f"),
            Ty::Bool => ("BOOL", "b"),
            Ty::Str => ("STR", "s"),
            Ty::ArrI64 | Ty::ArrF64 => ("ARR", "arr"),
            _ => return None,
        };
        tests.push(format!("args[{i}].tag == SUPER_TAG_{tag}"));
        let value = format!("args[{i}].as.{member}");
        if ty.is_arr() {
            let (kind, data) = match ty {
                Ty::ArrF64 => (1, "f64s"),
                _ => (2, "i64s"),
            };
            tests.push(format!("{value}->kind == {kind}"));
            given.push(format!("{value}->{data}"));
            given.push(format!("(int64_t){value}->len"));
        } else {
            given.push(value);
        }
    }
    if inst.ret.is_arr() {
        given.push("&n".into());
    }
    let call = format!("{}({})", inst_c_name(inst, id), given.join(", "));
    let mut out = format!("  if ({}) {{\n", tests.join(" && "));
    // Typed callers part an array that the callee changes from its other holders. Here nobody did.
    for (i, ty) in inst.params.iter().enumerate() {
        if ty.is_arr() && plan.owners.is_none_or(|o| o.takes(fi, i as u16)) {
            let _ = writeln!(
                out,
                "    args[{i}].as.arr = super_arr_own(args[{i}].as.arr);"
            );
        }
    }
    let result = match inst.ret {
        Ty::ArrI64 | Ty::ArrF64 => {
            let make = if inst.ret == Ty::ArrF64 { "af" } else { "ai" };
            let ty = inst.ret.cty();
            let _ = writeln!(out, "    int64_t n = 0;\n    {ty}p = {call};");
            let _ = writeln!(out, "    SuperVal r = sup_give_{make}(p, n);");
            "r".to_string()
        }
        ty => {
            let _ = writeln!(out, "    {}r = {call};", ty.cty());
            box_expr_of(ty, "r")
        }
    };
    // General code gives its arguments away; the typed instance only looks at them.
    for (i, ty) in inst.params.iter().enumerate() {
        if !ty.is_scalar() && !plan.takes_over(fi, i, *ty) {
            let _ = writeln!(out, "    super_drop(args[{i}]);");
        }
    }
    let _ = writeln!(out, "    return {result};\n  }}");
    Some((fi, out))
}

pub(super) fn unboxed_prelude() -> String {
    let mut s = String::from(UNBOXED_PRELUDE);
    s.push_str(UNBOXED_PRELUDE_TAIL);
    s
}

/// Values that hold no array in any typed instance.
///
/// `assumed`: what an earlier round found. Functions may have been typed since then that hand on
/// other values: what was something else once stays that.
fn flat_values(plan: &Plan<'_>, reach: &[usize], assumed: Option<&Flat>) -> Flat {
    let is_flat = |ty: Ty| !matches!(ty, Ty::Bot | Ty::Top | Ty::ArrEmpty) && !plan.holds_arr(ty);
    let mut ops: HashMap<usize, bool> = HashMap::new();
    let mut structs = HashSet::new();
    let mut params: HashMap<(usize, u16), bool> = HashMap::new();
    if let Some(known) = assumed {
        ops.extend(known.ops.iter().map(|pc| (*pc, true)));
        ops.extend(known.other_ops.iter().map(|pc| (*pc, false)));
        params.extend(known.params.iter().map(|param| (*param, true)));
        params.extend(known.other_params.iter().map(|param| (*param, false)));
        structs.clone_from(&known.structs);
    }
    for &i in reach {
        let inst = &plan.insts[i];
        for (pc, ty) in &inst.pushed {
            *ops.entry(*pc).or_insert(true) &= is_flat(*ty);
            if matches!(ty, Ty::Struct(_) | Ty::Opt(Part::Struct(_))) {
                structs.insert(*pc);
            }
        }
        for (p, ty) in inst.params.iter().enumerate() {
            if let Some(fi) = inst.fi {
                *params.entry((fi, p as u16)).or_insert(true) &= is_flat(*ty);
            }
        }
        for &(fi, p) in &inst.lists_in_place {
            params.insert((fi, p), false);
            // Those functions are one line of code.
            let entry = plan.chunk.functions[fi].entry as usize;
            let body = plan.chunk.ops.iter().enumerate().skip(entry);
            for (pc, op) in body.take_while(|(_, op)| !matches!(op, Op::Return)) {
                if matches!(op, Op::LoadLocal(s) if *s == p) {
                    ops.insert(pc, false);
                }
            }
        }
    }
    let mut found = Flat {
        structs,
        ..Flat::default()
    };
    for (pc, flat) in ops {
        let kind = if flat {
            &mut found.ops
        } else {
            &mut found.other_ops
        };
        kind.insert(pc);
    }
    for (param, flat) in params {
        let kind = if flat {
            &mut found.params
        } else {
            &mut found.other_params
        };
        kind.insert(param);
    }
    found
}

/// Plan the whole module. Always returns a usable [`Planned`]; when the module cannot be
/// unboxed `module_wrapper` is `None` and every reachable function is listed in `dyn_fns`.
pub(super) fn plan(
    chunk: &Chunk,
    interner: &Interner,
    analysis: &Analysis,
    outline_stmt_threshold: usize,
) -> Planned {
    // Tests check the boxed code of whole programs this way.
    if std::env::var_os("SUPER_BOXED_C").is_some() {
        return Planned {
            types: String::new(),
            decls: String::new(),
            defs: String::new(),
            module_wrapper: None,
            dyn_fns: (0..chunk.functions.len()).collect(),
            notes: Vec::new(),
            shares: false,
            parallel: false,
            entries: HashMap::new(),
        };
    }
    let global_moves = Rc::new(crate::moves::global_moves(chunk, interner));
    let mut banned: HashSet<u32> = HashSet::new();
    let mut boxed_reads: HashSet<u32> = HashSet::new();
    let mut attempts = 0;
    // Value classes come first: with them the ownership analysis knows which values are plain
    // data. The second round makes the copies it asks for.
    let mut owners: Option<TypedMarks> = None;
    // Found when it is known what runs as general code.
    let mut entered: Option<BTreeSet<usize>> = None;
    // The classes do not depend on who owns what.
    let mut found: Option<Found> = None;
    let mut flat: Option<Flat> = None;
    loop {
        attempts += 1;
        let mut p = Plan::new(chunk, interner, analysis, banned.clone());
        p.owners = owners.as_ref();
        p.global_moves = global_moves.clone();
        p.boxed_reads.clone_from(&boxed_reads);
        if let Some(found) = found.take() {
            p.go_on_from(found);
        }
        let (ok, all_entries, reach, dyn_set) = loop {
            let ok = fixpoint(&mut p, entered.as_ref().unwrap_or(&BTreeSet::new()));
            let entries = std::mem::take(&mut p.entries);
            let all_entries = entries.clone();
            p.entries = entries
                .into_iter()
                .filter(|&i| worth_entering(&p, i))
                .collect();
            let main = if ok { vec![0] } else { vec![] };
            let reach = reachable(&p, [main.clone(), p.entries.clone()].concat());
            // Functions needing boxed bodies.
            let mut seeds: BTreeSet<usize> = BTreeSet::new();
            if ok {
                for &i in &reachable(&p, main) {
                    seeds.extend(p.insts[i].dyn_calls.iter().copied());
                }
            } else {
                let (s, e) = module_range(chunk);
                for pc in s..e {
                    match &chunk.ops[pc] {
                        Op::Call(f, _)
                        | Op::CallMut(f, _, _)
                        | Op::Spawn(f)
                        | Op::MakeFn(f)
                        | Op::MakeClosure(f, _) => {
                            seeds.insert(*f as usize);
                        }
                        _ => {}
                    }
                }
            }
            // Values with a `drop` method have to be let go of in a fixed order.
            seeds.extend((0..chunk.functions.len()).filter(|f| chunk.functions[*f].drops));
            let methods = chunk.drops.kinds.iter().filter_map(|kind| kind.function);
            seeds.extend(methods.map(usize::from));
            let dyn_set = call_closure(chunk, &seeds);
            // What general code enters is known now, and comes on top of what there is.
            if entered.is_none() {
                let entries = enterable(chunk, &dyn_set);
                let more = !entries.is_empty();
                entered = Some(entries);
                if more {
                    p.entries.clear();
                    continue;
                }
            }
            break (ok, all_entries, reach, dyn_set);
        };
        // Globals written by boxed code cannot be typed statics; those it reads need a mirror.
        let mut new_ban = HashSet::new();
        let read_before = boxed_reads.len();
        if ok {
            for &fi in &dyn_set {
                let (s, e) = fn_range(chunk, fi);
                for pc in s..e.min(chunk.ops.len()) {
                    match &chunk.ops[pc] {
                        Op::StoreGlobal(sym) => {
                            new_ban.insert(sym.index());
                        }
                        Op::LoadGlobal(sym) => {
                            boxed_reads.insert(sym.index());
                        }
                        _ => {}
                    }
                }
            }
            new_ban.retain(|b| !banned.contains(b));
        }
        // No class depends on what general code reads: the next round makes the code for it.
        let more_reads = boxed_reads.len() > read_before;
        if !new_ban.is_empty() && attempts < 8 {
            banned.extend(new_ban);
            (owners, entered, flat) = (None, None, None);
            continue;
        }
        let typed = ok || !p.entries.is_empty();
        let now = typed.then(|| flat_values(&p, &reach, flat.as_ref()));
        if let Some(now) = now
            && (owners.is_none()
                || more_reads
                || flat.as_ref().is_some_and(|flat| now.breaks(flat)))
        {
            let typed = analysis.typed(chunk, interner, &now);
            flat = Some(now);
            found = Some(p.found(all_entries));
            owners = Some(typed);
            continue;
        }
        return finish(p, ok, reach, dyn_set, outline_stmt_threshold);
    }
}

/// Whether the value on top of the stack at `pc` is only popped: the result of a statement, or one
/// that is returned to callers without a use for it.
fn top_is_dropped(chunk: &Chunk, unused: &HashSet<usize>, mut pc: usize) -> bool {
    for _ in 0..8 {
        match chunk.ops.get(pc) {
            Some(Op::Pop) => return true,
            Some(Op::Return | Op::StoreLocal(_)) => return unused.contains(&pc),
            Some(Op::Nop) => pc += 1,
            Some(Op::Jump(t)) if *t as usize > pc => pc = *t as usize,
            _ => return false,
        }
    }
    false
}

/// The place that `step` leads to from where `base` is.
fn part_of(base: &V, step: Option<Step>) -> Option<Rc<Place>> {
    Some(Rc::new(base.place.as_ref()?.then(step?)))
}

/// Flat C layouts of every inferred value struct. Ids are dense and a nested struct is
/// always registered before its parent literal, so id order is a valid definition order.
fn struct_typedefs(plan: &Plan<'_>) -> String {
    let mut out = String::new();
    if plan.structs.is_empty() && plan.options.is_empty() {
        return out;
    }
    let _ = writeln!(out, "/* --- unboxed value structs --- */");
    // Array-of-struct fields point at structs that may be registered later (a `[]` field
    // widens after its first push), so every tag is declared up front.
    let any_ptr = plan
        .structs
        .iter()
        .any(|d| d.fields.iter().any(|f| matches!(f.ty, Ty::ArrStruct(_))));
    if any_ptr {
        for id in 0..plan.structs.len() {
            let cname = struct_c_name(id as u32);
            let _ = writeln!(out, "typedef struct {cname} {cname};");
        }
    }
    let options = plan.all_options();
    for part in options
        .iter()
        .filter(|part| part.ty().struct_id().is_none())
    {
        option_typedef(*part, &mut out);
    }
    for id in struct_order(plan, |ty| ty.inner_struct()) {
        let def = &plan.structs[id as usize];
        let cname = struct_c_name(id);
        let label = def.label.as_deref().unwrap_or("record");
        let _ = writeln!(out, "typedef struct {cname} {{ /* {} */", escape(label));
        let mut members = 0;
        for f in &def.fields {
            if matches!(f.ty, Ty::ArrEmpty | Ty::Unit) {
                continue;
            }
            members += 1;
            let _ = writeln!(out, "  {}{};", f.cty(), f.member);
            if f.ty.is_arr() {
                let _ = writeln!(out, "  int64_t {};", len_member(&f.member));
            }
        }
        if members == 0 {
            let _ = writeln!(out, "  char sup_empty_;");
        }
        let _ = writeln!(out, "}} {cname};");
        if options.contains(&Part::Struct(id)) {
            option_typedef(Part::Struct(id), &mut out);
        }
    }
    out
}

fn option_typedef(part: Part, out: &mut String) {
    let (name, cty) = (part.name(), part.ty().cty());
    let _ = writeln!(out, "typedef struct {{ bool is; {cty}v; }} sup_{name}_t;");
}

/// Struct ids ordered so every struct follows the structs that `needs` finds in its fields.
fn struct_order(plan: &Plan<'_>, needs: fn(Ty) -> Option<u32>) -> Vec<u32> {
    fn visit(
        plan: &Plan<'_>,
        needs: fn(Ty) -> Option<u32>,
        id: u32,
        seen: &mut [bool],
        out: &mut Vec<u32>,
    ) {
        if std::mem::replace(&mut seen[id as usize], true) {
            return;
        }
        for f in &plan.structs[id as usize].fields {
            if let Some(inner) = needs(f.ty) {
                visit(plan, needs, inner, seen, out);
            }
        }
        out.push(id);
    }
    let mut seen = vec![false; plan.structs.len()];
    let mut out = Vec::with_capacity(plan.structs.len());
    for id in 0..plan.structs.len() as u32 {
        visit(plan, needs, id, &mut seen, &mut out);
    }
    out
}

/// `sup_box_s{id}`: the boxed form of value structs
/// (printing, boxed callees, `@` write-back from boxed code, global mirrors), `sup_box_as{id}`
/// snapshot boxing of struct arrays, and the helpers that hold, release and copy what the fields
/// of a struct hold.
fn struct_helpers(plan: &Plan<'_>) -> String {
    let mut out = String::new();
    let order = struct_order(plan, Ty::struct_id);
    let options = plan.all_options();
    for part in options
        .iter()
        .filter(|part| part.ty().struct_id().is_none())
    {
        option_owner_helpers(plan, *part, &mut out);
        option_box_helpers(plan, *part, &mut out);
    }
    for &id in &order {
        if plan.holds_ptr(Ty::Struct(id)) {
            let _ = writeln!(
                out,
                "static void sup_parts_S{id}(void *p, int64_t n, int by);"
            );
        }
    }
    for &id in &order {
        struct_owner_helpers(plan, id, &mut out);
        if options.contains(&Part::Struct(id)) {
            option_owner_helpers(plan, Part::Struct(id), &mut out);
        }
    }
    for id in order {
        let def = &plan.structs[id as usize];
        let cname = struct_c_name(id);
        if plan.boxable(id) {
            let label = def
                .label
                .as_deref()
                .map(|l| format!("\"{}\"", escape(l)))
                .unwrap_or_else(|| "NULL".into());
            let _ = writeln!(out, "static inline SuperVal sup_box_s{id}({cname} v) {{");
            let head = match def.function {
                Some(_) if def.fields.is_empty() => "  (void)v;".to_string(),
                Some(_) => format!("  SuperVal env[{}];", def.fields.len()),
                None => format!(
                    "  SuperObj *o = super_obj_alloc({}, 0, {label});",
                    def.fields.len()
                ),
            };
            let _ = writeln!(out, "{head}");
            for (i, f) in def.fields.iter().enumerate() {
                let m = format!("v.{}", f.member);
                let boxed = match f.ty {
                    Ty::Struct(c) => format!("sup_box_s{c}({m})"),
                    Ty::Opt(part) => format!("sup_box_{}({m})", part.name()),
                    Ty::ArrEmpty => "super_arr(super_arr_alloc(0))".into(),
                    Ty::Dyn => format!("super_clone({m})"),
                    Ty::Str => format!("super_str(sup_hold_text({m}))"),
                    t if t.is_iter_arr() => {
                        box_list(t, &m, &format!("v.{}", len_member(&f.member)))
                    }
                    t => box_expr_of(t, &m),
                };
                let key = escape(&f.name);
                let put = match def.function {
                    Some(_) => format!("env[{i}] = {boxed};"),
                    None => format!("super_obj_put(o, SUP_LIT(\"{key}\"), {boxed});"),
                };
                let _ = writeln!(out, "  {put}");
            }
            let end = match (def.function, def.fields.len()) {
                (Some(fi), 0) => format!("super_fn({fi}, 0, NULL)"),
                (Some(fi), n) => format!("super_fn({fi}, {n}, env)"),
                (None, _) => "super_obj_val(o)".to_string(),
            };
            let _ = writeln!(out, "  return {end};\n}}");
            let _ = writeln!(
                out,
                "static inline SuperVal sup_box_as{id}(const {cname} *p, int64_t n) {{"
            );
            let _ = writeln!(out, "  size_t len = n > 0 ? (size_t)n : 0;");
            let _ = writeln!(out, "  SuperArr *a = super_arr_alloc(len);");
            let _ = writeln!(
                out,
                "  for (size_t k = 0; k < len; ++k) a->items[k] = sup_box_s{id}(p[k]);"
            );
            let _ = writeln!(out, "  a->len = len;");
            let _ = writeln!(out, "  return super_arr(a);\n}}");
            struct_json_helpers(def, id, &mut out);
            if options.contains(&Part::Struct(id)) {
                option_box_helpers(plan, Part::Struct(id), &mut out);
            }
        }
    }
    out
}

/// Hold and copy an optional value.
fn option_owner_helpers(plan: &Plan<'_>, part: Part, out: &mut String) {
    let (name, ty) = (part.name(), part.ty());
    if !plan.holds_ptr(ty) {
        return;
    }
    let mut helper = |what: &str, text: &str| {
        let value = match part {
            Part::Struct(id) => format!("sup_{what}_s{id}(o.v)"),
            _ => format!("{text}(o.v)"),
        };
        let _ = writeln!(
            out,
            "static inline sup_{name}_t sup_{what}_{name}(sup_{name}_t o) {{ \
             if (o.is) o.v = {value}; return o; }}"
        );
    };
    helper("hold", "sup_hold_text");
    match part {
        Part::Struct(id) if plan.holds_arr(ty) => {
            if plan.copyable(id, &mut Vec::new()) {
                helper("dup", "");
            }
        }
        _ => helper("keep", "sup_req_keep_str"),
    }
}

/// Make a general value of an optional one.
fn option_box_helpers(plan: &Plan<'_>, part: Part, out: &mut String) {
    let (name, ty) = (part.name(), part.ty());
    let boxed = match part {
        Part::Struct(id) if !plan.boxable(id) => return,
        Part::Struct(id) => format!("sup_box_s{id}(o.v)"),
        Part::Str => "super_str(sup_hold_text(o.v))".to_string(),
        _ => box_expr_of(ty, "o.v"),
    };
    let _ = writeln!(
        out,
        "static inline SuperVal sup_box_{name}(sup_{name}_t o) {{ \
         return o.is ? {boxed} : SUPER_NULL; }}"
    );
}

/// `sup_json_s{id}` writes a struct as JSON, its fields in the order of their names, and
/// `sup_json_as{id}` writes a list of them.
fn struct_json_helpers(def: &SDef, id: u32, out: &mut String) {
    let cname = struct_c_name(id);
    let mut fields: Vec<_> = def.fields.iter().collect();
    fields.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    let _ = writeln!(
        out,
        "static inline void sup_json_s{id}(SupBuf *b, {cname} v) {{"
    );
    let mut before = "{".to_string();
    for f in fields {
        let key = escape(&format!("{before}\"{}\":", f.name));
        let _ = writeln!(out, "  sup_buf_add(b, \"{key}\", sizeof \"{key}\" - 1);");
        let m = format!("v.{}", f.member);
        let _ = writeln!(
            out,
            "  {};",
            json_write(f.ty, &m, &format!("v.{}", len_member(&f.member)))
        );
        before = ",".to_string();
    }
    let end = if before == "{" { "{}" } else { "}" };
    let _ = writeln!(out, "  sup_buf_push(b, \"{end}\");\n}}");
    let _ = writeln!(
        out,
        "SUP_JSON_LIST(sup_json_as{id}, const {cname}, sup_json_s{id})"
    );
}

/// The call that writes the value `e` of the type `ty` to `b` as JSON.
fn json_write(ty: Ty, e: &str, len: &str) -> String {
    match ty {
        Ty::I64 => format!("sup_buf_int(b, {e})"),
        Ty::F64 => format!("sup_json_float(b, {e})"),
        Ty::Bool => format!("sup_json_bool(b, {e})"),
        Ty::Str => format!("super_json_quote(b, {e})"),
        Ty::Dyn => format!("super_json_into(b, {e}, 1)"),
        Ty::Struct(id) => format!("sup_json_s{id}(b, {e})"),
        Ty::Unit => "sup_buf_add(b, \"null\", 4)".to_string(),
        Ty::Opt(part) => {
            let value = json_write(part.ty(), &format!("{e}.v"), "0");
            format!("if ({e}.is) {value}; else sup_buf_add(b, \"null\", 4)")
        }
        Ty::ArrI64 => format!("sup_json_ai(b, {e}, {len})"),
        Ty::ArrF64 => format!("sup_json_af(b, {e}, {len})"),
        Ty::ArrStr => format!("sup_json_astr(b, {e}, {len})"),
        Ty::ArrBool => format!("sup_json_ab(b, {e}, {len})"),
        Ty::ArrN(num) => format!("sup_json_{}(b, {e}, {len})", list_name(num)),
        Ty::ArrAI | Ty::ArrEmpties => format!("sup_json_aai(b, {e}, {len})"),
        Ty::ArrAF => format!("sup_json_aaf(b, {e}, {len})"),
        Ty::ArrRows(num) => format!("{}_json(b, {e}, {len})", rows_name(num)),
        Ty::ArrStruct(id) => format!("sup_json_as{id}(b, {e}, {len})"),
        _ => "sup_buf_push(b, \"[]\")".to_string(),
    }
}

/// Hold, release and copy a struct whose fields hold something.
fn struct_owner_helpers(plan: &Plan<'_>, id: u32, out: &mut String) {
    if !plan.holds_ptr(Ty::Struct(id)) {
        return;
    }
    let def = &plan.structs[id as usize];
    let cname = struct_c_name(id);
    let owning = || {
        let fields = def.fields.iter();
        fields.filter(|f| f.ty != Ty::ArrEmpty && plan.holds_ptr(f.ty))
    };
    // `v` with every owning field replaced by `new(field class, value, length)`.
    let mut each = |head: String, new: &dyn Fn(Ty, &str, &str) -> String| {
        let _ = writeln!(out, "static inline {cname} {head}({cname} v) {{");
        for f in owning() {
            let m = format!("v.{}", f.member);
            let e = new(f.ty, &m, &format!("v.{}", len_member(&f.member)));
            let _ = writeln!(out, "  {m} = {e};");
        }
        let _ = writeln!(out, "  return v;\n}}");
    };
    let hold = |ty: Ty, m: &str, _: &str| match ty {
        Ty::Str => format!("sup_hold_text({m})"),
        Ty::Struct(c) => format!("sup_hold_s{c}({m})"),
        Ty::Opt(part) => format!("sup_hold_{}({m})", part.name()),
        Ty::Dyn => format!("super_clone({m})"),
        t => format!("({})sup_hold({m})", t.cty().trim_end()),
    };
    each(format!("sup_hold_s{id}"), &hold);
    if plan.holds_arr(Ty::Struct(id)) {
        if plan.copyable(id, &mut Vec::new()) {
            let _ = writeln!(
                out,
                "static inline {cname} *sup_dup_as{id}(const {cname} *p, int64_t n);"
            );
            let mut each = |head: String, new: &dyn Fn(Ty, &str, &str) -> String| {
                let _ = writeln!(out, "static inline {cname} {head}({cname} v) {{");
                for f in owning() {
                    let m = format!("v.{}", f.member);
                    let e = new(f.ty, &m, &format!("v.{}", len_member(&f.member)));
                    let _ = writeln!(out, "  {m} = {e};");
                }
                let _ = writeln!(out, "  return v;\n}}");
            };
            each(format!("sup_dup_s{id}"), &|ty, m, n| match ty {
                Ty::Struct(c) if plan.holds_arr(ty) => format!("sup_dup_s{c}({m})"),
                Ty::Opt(part) if plan.holds_arr(ty) => format!("sup_dup_{}({m})", part.name()),
                t if t.is_arr() => dup_expr(plan, t, m, n),
                t => hold(t, m, n),
            });
            let _ = writeln!(
                out,
                "static inline {cname} *sup_dup_as{id}(const {cname} *p, int64_t n) {{\n  \
                 {cname} *q = ({cname} *)sup_dup(p, n, sizeof *p, nullptr);\n  \
                 for (int64_t i = 0; i < n; ++i) q[i] = sup_dup_s{id}(q[i]);\n  \
                 return q;\n}}"
            );
        }
    } else {
        // For a global that is set during a request.
        each(format!("sup_keep_s{id}"), &|ty, m, _| match ty {
            Ty::Struct(c) => format!("sup_keep_s{c}({m})"),
            Ty::Opt(part) => format!("sup_keep_{}({m})", part.name()),
            Ty::Dyn => format!("super_keep(super_clone({m}), NULL)"),
            _ => format!("sup_req_keep_str({m})"),
        });
    }
    let _ = writeln!(out, "static inline void sup_drop_s{id}({cname} v) {{");
    for f in owning() {
        let (m, n) = (
            format!("v.{}", f.member),
            format!("v.{}", len_member(&f.member)),
        );
        let _ = writeln!(out, "  {}", drop_code(plan, f.ty, &m, &n));
    }
    let _ = writeln!(
        out,
        "}}\nstatic void sup_parts_S{id}(void *p, int64_t n, int by) {{\n  \
         {cname} *t = ({cname} *)p;\n  \
         for (int64_t i = 0; i < n; ++i) {{ if (by > 0) (void)sup_hold_s{id}(t[i]); else sup_drop_s{id}(t[i]); }}\n}}"
    );
}

/// The C identifiers in `text`.
fn idents(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|id| !id.is_empty())
}

/// Function that walks the elements of array class `arr`, for elements that hold memory.
fn parts_fn(plan: &Plan<'_>, arr: Ty) -> String {
    match arr {
        Ty::ArrStr => "sup_parts_s".into(),
        Ty::ArrAI | Ty::ArrEmpties => "sup_parts_ai".into(),
        Ty::ArrAF => "sup_parts_af".into(),
        Ty::ArrRows(num) => format!("{}_parts", rows_name(num)),
        Ty::ArrStruct(id) if plan.holds_ptr(Ty::Struct(id)) => format!("sup_parts_S{id}"),
        _ => "NULL".into(),
    }
}

/// Statement that gives up the hold of `a` (an array of `n` elements).
fn drop_code(plan: &Plan<'_>, ty: Ty, a: &str, n: &str) -> String {
    match ty {
        Ty::Dyn => format!("super_drop({a});"),
        Ty::Struct(id) => format!("sup_drop_s{id}({a});"),
        // What is missing is empty, and that can be given up.
        Ty::Opt(part) => drop_code(plan, part.ty(), &format!("{a}.v"), n),
        t if t.is_arr() => match parts_fn(plan, t).as_str() {
            "NULL" => format!("sup_drop({a});"),
            parts => format!("sup_drop_arr({a}, {n}, {parts});"),
        },
        _ => format!("sup_drop({a});"),
    }
}

/// The list of empty lists `rows` as one of class `to`, which has the same layout.
fn retyped(to: Ty, rows: &str) -> String {
    format!("({})sup_retyped({rows})", to.cty().trim_end())
}

/// A copy of the `n` elements at `a` that shares no array with it.
fn dup_expr(plan: &Plan<'_>, ty: Ty, a: &str, n: &str) -> String {
    match ty {
        Ty::ArrStruct(id) if plan.holds_arr(Ty::Struct(id)) => format!("sup_dup_as{id}({a}, {n})"),
        Ty::ArrAI | Ty::ArrEmpties => format!("sup_dup_aa({a}, {n})"),
        Ty::ArrAF => format!("sup_dup_aaf({a}, {n})"),
        Ty::ArrRows(num) => format!("{}_dup({a}, {n})", rows_name(num)),
        t => format!(
            "({})sup_dup({a}, {n}, sizeof({}), {})",
            t.cty().trim_end(),
            t.c_elem(),
            parts_fn(plan, t)
        ),
    }
}

fn finish(
    plan: Plan<'_>,
    ok: bool,
    reach: Vec<usize>,
    dyn_set: BTreeSet<usize>,
    outline_stmt_threshold: usize,
) -> Planned {
    let mut notes = Vec::new();
    for inst in &plan.insts {
        if let Some(reason) = &inst.failed {
            notes.push(format!(
                "/* boxed fallback: {} — {} */",
                inst.name,
                reason.replace("*/", "* /")
            ));
        }
    }
    notes.sort();
    notes.dedup();
    if !ok && plan.entries.is_empty() {
        return Planned {
            types: String::new(),
            decls: String::new(),
            defs: String::new(),
            module_wrapper: None,
            dyn_fns: dyn_set.into_iter().collect(),
            notes,
            shares: false,
            parallel: false,
            entries: HashMap::new(),
        };
    }
    let types = struct_typedefs(&plan);
    let mut decls = format!("{UNBOX_ARR_HELPERS}{}", struct_helpers(&plan));
    let mut defs = String::new();
    // Typed globals.
    let _ = writeln!(decls, "/* --- typed module globals --- */");
    for (idx, g) in &plan.globals {
        let sym = super_core::SymId::from_index(*idx);
        let Some(sym) = sym else { continue };
        if plan.banned.contains(idx) {
            continue;
        }
        let name = plan.global_name(*idx, sym);
        match g.ty {
            ty if ty.is_arr() => {
                let _ = writeln!(decls, "static {}{name} = nullptr;", ty.cty());
                let _ = writeln!(decls, "static int64_t {name}_n = 0;");
            }
            ty if ty.is_scalar() || ty == Ty::Str || ty.is_struct() => {
                let _ = writeln!(decls, "static {}{name} = {};", ty.cty(), ty.zero());
            }
            _ => {}
        }
    }
    let _ = writeln!(decls, "/* --- unboxed instances --- */");
    let sig_of = |i: usize| -> String {
        let inst = &plan.insts[i];
        let ret = if inst.ret.is_arr() {
            inst.ret.cty().to_string()
        } else {
            match inst.ret {
                Ty::Unit | Ty::Bot => "void ".into(),
                t => t.cty().to_string(),
            }
        };
        let params = if inst.sig_params.is_empty() {
            "void".to_string()
        } else {
            inst.sig_params.clone()
        };
        let small = inst.nops <= 64 && !inst.has_loops;
        let mut quals = String::from("static ");
        let always = inst
            .fi
            .map(|fi| plan.chunk.functions[fi].always_inline)
            .unwrap_or(false);
        if always || (inst.leaf_pure && small) {
            quals = "static inline __attribute__((always_inline)) ".into();
        }
        let attr = if inst.leaf_pure {
            " [[unsequenced]]"
        } else {
            ""
        };
        format!("{quals}{ret}{}({params}){attr}", inst_c_name(inst, i))
    };
    for &i in &reach {
        if plan.insts[i].fi.is_some() {
            let _ = writeln!(decls, "{};", sig_of(i));
        }
    }
    let main = |decls: &mut String| {
        writeln!(decls, "static {} super_u_module(void);", {
            if plan.insts[0].exit_super_val {
                "SuperVal".to_string()
            } else {
                match plan.insts[0].ret {
                    Ty::Unit | Ty::Bot => "void".to_string(),
                    t => t.cty().trim_end().to_string(),
                }
            }
        })
    };
    if ok {
        let _ = main(&mut decls);
    }
    let mut outline_helpers = String::new();
    let mut shares = false;
    for &i in &reach {
        let inst = &plan.insts[i];
        let header = if inst.fi.is_none() {
            let rt = if inst.exit_super_val {
                "SuperVal".to_string()
            } else {
                match inst.ret {
                    Ty::Unit | Ty::Bot => "void".to_string(),
                    t => t.cty().trim_end().to_string(),
                }
            };
            format!("static {rt} super_u_module(void)")
        } else {
            sig_of(i)
        };
        let c_name = if inst.fi.is_none() {
            "super_u_module".to_string()
        } else {
            inst_c_name(inst, i)
        };
        // Frame fields: declared locals + by-value / pointer parameters.
        let mut fields = super::outline::parse_decl_fields(&inst.decls);
        for pv in &inst.param_vars {
            if fields.iter().any(|f| f.name == *pv) {
                continue;
            }
            // Recover a C type from the signature text when possible.
            if let Some(cty) = param_cty_from_sig(&inst.sig_params, pv) {
                fields.push(super::outline::FrameField {
                    cty,
                    name: pv.clone(),
                });
            }
        }
        let (body, helpers) = match super::outline::outline_if_needed(
            &c_name,
            &inst.decls,
            &inst.body,
            &fields,
            outline_stmt_threshold,
        ) {
            Some(ol) => (ol.body, ol.helpers),
            None => (inst.body.clone(), String::new()),
        };
        if !helpers.is_empty() {
            outline_helpers.push_str(&helpers);
            outline_helpers.push('\n');
        }
        let around = super::share::Around {
            name: &c_name,
            params: &inst.sig_params,
            decls: &inst.decls,
            fields: &fields,
        };
        let (body, shared) = super::share::share_loops(&around, &body);
        shares |= !shared.is_empty();
        let checked = |code| super::bits::count_ones(&super::ranges::check_before_loops(code));
        let (body, shared) = (checked(&body), checked(&shared));
        defs.push_str(&shared);
        let _ = writeln!(defs, "{header} {{");
        defs.push_str(&inst.decls);
        defs.push_str(&inst.prologue);
        defs.push_str(&body);
        if !body.contains("return") && !header.contains(" void ") {
            defs.push_str(super::NEVER_RETURNS);
        }
        let _ = writeln!(defs, "}}\n");
    }
    if !outline_helpers.is_empty() {
        // Helpers must appear before the functions that call them.
        defs = format!("{outline_helpers}\n{defs}");
        let _ = writeln!(
            decls,
            "/* --- outlined helpers (forward) — see definitions before instances --- */"
        );
    }
    let wrapper = {
        let m = &plan.insts[0];
        let mut w = String::from("static SuperVal super_module_main(void) {\n");
        if m.exit_super_val {
            // Boxed `+main` SuperVal is the process exit code / status.
            w.push_str("  return super_u_module();\n");
        } else {
            match m.ret {
                Ty::Unit | Ty::Bot => {
                    w.push_str("  super_u_module();\n  return SUPER_NULL;\n");
                }
                Ty::I64 => w.push_str("  return super_int(super_u_module());\n"),
                Ty::F64 => w.push_str("  return super_float(super_u_module());\n"),
                Ty::Bool => w.push_str("  return super_bool(super_u_module());\n"),
                Ty::Str => w.push_str("  return super_str(super_u_module());\n"),
                Ty::Dyn => w.push_str("  return super_u_module();\n"),
                _ => w.push_str("  (void)super_u_module();\n  return SUPER_NULL;\n"),
            }
        }
        w.push_str("}\n");
        w
    };
    Planned {
        types,
        decls,
        defs,
        module_wrapper: ok.then_some(wrapper),
        entries: plan
            .entries
            .iter()
            .filter_map(|&i| enter_typed(&plan, i))
            .collect(),
        dyn_fns: dyn_set.into_iter().collect(),
        notes,
        shares,
        parallel: reach.iter().any(|&i| plan.insts[i].parallel),
    }
}

const UNBOXED_PRELUDE: &str = r#"
/* --- unboxed helpers (static inline; folded away by cc -O3) --- */
static inline int64_t sup_idiv(int64_t a, int64_t b) {
  if (b == 0) sup_div_zero(a, false);
  if (b == -1) return (int64_t)(0ull - (uint64_t)a);
  return a / b;
}
static inline int64_t sup_irem(int64_t a, int64_t b) {
  if (b == 0) sup_div_zero(a, true);
  if (b == -1) return 0;
  return a % b;
}
/* Remainder with the sign of the divisor's magnitude: never negative. */
static inline double sup_fmod(double x, double y) [[unsequenced]] {
  double r = fmod(x, y);
  return r < 0.0 ? r + fabs(y) : r;
}
static inline int64_t sup_shl(int64_t a, int64_t b) [[unsequenced]] { return (int64_t)((uint64_t)a << (b & 63)); }
static inline int64_t sup_shr(int64_t a, int64_t b) [[unsequenced]] { return a >> (b & 63); }
static inline int64_t sup_ushr(int64_t a, int64_t b) [[unsequenced]] { return (int64_t)((uint64_t)a >> (b & 63)); }
static inline int64_t sup_iabs(int64_t a) [[unsequenced]] { return a < 0 ? (int64_t)(0ull - (uint64_t)a) : a; }
static inline int64_t sup_max0(int64_t a) [[unsequenced]] { return a < 0 ? 0 : a; }
/* Status of the last fallible (`T!`) / optional (`T?`) unboxed call: nullptr = present,
   sup_none_msg = `none`, anything else = the `fail` message, with one holder. Callers move it into
   a local right after the call and reset it, so it is always nullptr between calls. */
SUP_TEXT(sup_none_msg, "none");
[[maybe_unused]] static _Thread_local const char *sup_err_msg = nullptr;
static inline const char *sup_err_text(const char *e) {
  return (e && e != sup_none_msg) ? e : SUP_LIT("");
}
/* What is there instead of a value, taking the text over. */
static inline SuperVal sup_absent(const char *e) {
  if (e != sup_none_msg) return super_err(e);
  sup_drop(e);
  return SUPER_NULL;
}
static inline int64_t sup_to_i64(double x) [[unsequenced]] {
  if (x != x) return 0;
  if (x >= 9223372036854775807.0) return INT64_MAX;
  if (x <= -9223372036854775808.0) return INT64_MIN;
  return (int64_t)x;
}
/* Are all of `low..=high` indexes of a list with `n` elements? */
static inline bool sup_span(int64_t low, int64_t high, int64_t n) [[unsequenced]] {
  return (uint64_t)low < (uint64_t)n && (uint64_t)high < (uint64_t)n && low <= high;
}
static inline int64_t sup_ld_i(const int64_t *p, int64_t n, int64_t i) {
  return p[sup_ix(i, n)];
}
static inline double sup_ld_f(const double *p, int64_t n, int64_t i) {
  return p[sup_ix(i, n)];
}
static inline const char *sup_ld_s(const char *const *p, int64_t n, int64_t i) {
  return p[sup_ix(i, n)];
}
static inline void sup_st_i(int64_t *p, int64_t n, int64_t i, int64_t v) {
  p[sup_ix(i, n)] = v;
}
/* bulk `@memset(a[0..want], v)` — libc memset for 0 and -1 (all-bits-one). */
static inline void sup_arr_memset_i64(int64_t *p, int64_t len, int64_t want, int64_t v) {
  if (!p || want <= 0) return;
  size_t n = (size_t)((want < len) ? want : len);
  if (v == 0) { memset(p, 0, n * sizeof(int64_t)); return; }
  if (v == (int64_t)-1) { memset(p, 0xff, n * sizeof(int64_t)); return; }
  /* Word-fill: unroll ×4 so pathfinding INF clears are not a scalar store loop. */
  size_t i = 0;
  for (; i + 4 <= n; i += 4) {
    p[i] = v; p[i + 1] = v; p[i + 2] = v; p[i + 3] = v;
  }
  for (; i < n; ++i) p[i] = v;
}
static inline void sup_st_f(double *p, int64_t n, int64_t i, double v) {
  p[sup_ix(i, n)] = v;
}
static inline void sup_st_s(const char **p, int64_t n, int64_t i, const char *v) {
  p[sup_ix(i, n)] = v;
}
static inline bool sup_ld_b(const bool *p, int64_t n, int64_t i) {
  return p[sup_ix(i, n)];
}
static inline void sup_st_b(bool *p, int64_t n, int64_t i, bool v) {
  p[sup_ix(i, n)] = v;
}
/* A whole number on its way to a place of fewer bits. */
#define SUP_FIT(NAME, SIGN, TYPE)                                                  \
  static inline TYPE sup_fit_##NAME(int64_t v) {                                   \
    if (__builtin_expect((int64_t)(TYPE)v != v, 0)) sup_misfit(SIGN, v);           \
    return (TYPE)v;                                                                \
  }                                                                                \
  static inline TYPE sup_part_##NAME(int64_t v, const char *list) {                \
    if (__builtin_expect((int64_t)(TYPE)v != v, 0)) sup_misfit_in(list, v);        \
    return (TYPE)v;                                                                \
  }
[[noreturn, gnu::cold, gnu::noinline]] static void sup_misfit(char sign, int64_t v);
[[noreturn, gnu::cold, gnu::noinline]] static void sup_misfit_in(const char *list, int64_t v);
SUP_FIT(i8, 'c', int8_t) SUP_FIT(i16, 'h', int16_t) SUP_FIT(i32, 'w', int32_t)
SUP_FIT(u8, 'C', uint8_t) SUP_FIT(u16, 'H', uint16_t) SUP_FIT(u32, 'W', uint32_t)
/* Fused big-endian u32 store/load on dense u8 buffers (big-endian writeInt/readInt). */
static inline void sup_be32_put_u8(uint8_t *p, int64_t n, int64_t at, int64_t v) {
  if (at < 0 || at > n - 4) sup_oob(at < 0 ? at : at + 3, n);
  uint32_t x = (uint32_t)v;
  p[at] = (uint8_t)(x >> 24);
  p[at + 1] = (uint8_t)(x >> 16);
  p[at + 2] = (uint8_t)(x >> 8);
  p[at + 3] = (uint8_t)x;
}
static inline int64_t sup_be32_get_u8(const uint8_t *p, int64_t n, int64_t at) {
  if (at < 0 || at > n - 4) return 0;
  return ((int64_t)p[at] << 24) | ((int64_t)p[at + 1] << 16) | ((int64_t)p[at + 2] << 8) | (int64_t)p[at + 3];
}
typedef struct { int64_t *p; int64_t n; } sup_ai_t;
static inline sup_ai_t sup_ld_aa(const sup_ai_t *p, int64_t n, int64_t i) {
  return p[sup_ix(i, n)];
}
typedef struct { double *p; int64_t n; } sup_af_t;
static inline sup_af_t sup_ld_aaf(const sup_af_t *p, int64_t n, int64_t i) {
  return p[sup_ix(i, n)];
}
/* The same list as one with rows of another class. C assumes that nobody reads through one of
   these types what was written through another, so all of that has to be in memory first. */
static inline void *sup_retyped(void *p) {
  __asm__ volatile("" : "+r"(p) : : "memory");
  return p;
}
/* Zeroed storage for typed arrays. */
static inline void *sup_zeroed(int64_t n, size_t esz) {
  size_t bytes = (size_t)(n > 0 ? n : 1) * esz;
  bool small = bytes <= 2048 || sup_req_active() || sup_conn_active();
  return small ? sup_new_zeroed(bytes) : sup_new_lined(bytes);
}
/* Elements of a buffer that hold something themselves come with a function that adds a holder to
   each of `n` (`+1`) or takes one away (`-1`); it is NULL for plain numbers. */
typedef void SupParts(void *p, int64_t n, int by);
/* A copy of `n` elements with room for `cap`. */
static inline void *sup_dup_room(const void *p, int64_t n, int64_t cap, size_t esz, SupParts *parts) {
  void *q = sup_new((size_t)(cap > 0 ? cap : 1) * esz);
  if (n > 0) {
    memcpy(q, p, (size_t)n * esz);
    if (parts) parts(q, n, 1);
  }
  return q;
}
static inline void *sup_dup(const void *p, int64_t n, size_t esz, SupParts *parts) {
  return p ? sup_dup_room(p, n, n, esz, parts) : nullptr;
}
/* Storage for `n` elements that the caller fills. */
static inline void *sup_room(int64_t n, size_t esz) { return sup_new((size_t)(n > 0 ? n : 1) * esz); }
/* Give up one hold on an array of `n` elements. */
static inline void sup_drop_arr(const void *p, int64_t n, SupParts *parts) {
  if (!p) return;
  SupHead *h = SUP_HEAD(p);
  if (SUP_RC_GET(&h->rc) <= 0 || SUP_RC_DEC(&h->rc) != 0) return;
  if (parts) parts((void *)p, n, -1);
  sup_free_block(p);
}
/* `p` with room for `nc` elements, taking it over. Another holder keeps the old one. */
[[gnu::noinline]] static void *sup_regrow(void *p, int64_t n, int64_t nc, int64_t *cap, size_t esz, SupParts *parts) {
  *cap = nc;
  if (!p || sup_sole(p)) return sup_resize(nullptr, p, (size_t)(n > 0 ? n : 0) * esz, (size_t)(nc > 0 ? nc : 1) * esz);
  void *q = sup_dup_room(p, n, nc, esz, parts);
  sup_drop_arr(p, n, parts);
  return q;
}
/* An append ran out of room (n == cap): move to a buffer of twice the capacity. */
static inline void *sup_grow(const void *p, int64_t n, int64_t *cap, size_t esz, SupParts *parts) {
  int64_t nc = *cap > 0 ? *cap * 2 : 8;
  if (nc <= n) nc = n * 2 + 8;
  return sup_regrow((void *)p, n, nc, cap, esz, parts);
}
/* `y = push(x, v)`: fresh buffer with room for further appends through `y`. */
static inline void *sup_push_copy(const void *p, int64_t n, int64_t *cap, size_t esz, SupParts *parts) {
  int64_t nc = (n + 1) * 2;
  if (nc < 8) nc = 8;
  *cap = nc;
  return sup_dup_room(p, n, nc, esz, parts);
}
/* How many elements fit where `n` are now, for the only holder of the buffer. */
static inline int64_t sup_spare(const void *p, int64_t n, size_t esz) {
  return p && sup_sole(p) ? sup_cap(p) / (int64_t)esz : n;
}
/* The only holder of `n` elements, taking `p` over. */
static inline void *sup_own(void *p, int64_t n, int64_t *cap, size_t esz, SupParts *parts) {
  if (!p || sup_sole(p)) return p;
  return sup_regrow(p, n, n, cap, esz, parts);
}
/* The first `to` of `n` elements, taking `p` over. Another holder keeps all of them. */
static inline void *sup_cut_list(void *p, int64_t n, int64_t to, int64_t *cap, size_t esz, SupParts *parts) {
  *cap = to;
  if (!p || to >= n) { *cap = sup_spare(p, n, esz); return p; }
  if (!sup_sole(p)) {
    if (!parts) return p;
    void *q = sup_dup_room(p, to, to, esz, parts);
    sup_drop_arr(p, n, parts);
    return q;
  }
  if (parts) parts((char *)p + (size_t)to * esz, n - to, -1);
  *cap = sup_cap(p) / (int64_t)esz;
  return p;
}
static void sup_parts_s(void *p, int64_t n, int by) {
  const char **t = (const char **)p;
  for (int64_t i = 0; i < n; ++i) { if (by > 0) (void)sup_hold(t[i]); else sup_drop(t[i]); }
}
/* Rows of plain numbers; both row types start with the pointer. */
static void sup_parts_ai(void *p, int64_t n, int by) {
  sup_ai_t *t = (sup_ai_t *)p;
  for (int64_t i = 0; i < n; ++i) { if (by > 0) (void)sup_hold(t[i].p); else sup_drop(t[i].p); }
}
static void sup_parts_af(void *p, int64_t n, int by) {
  sup_af_t *t = (sup_af_t *)p;
  for (int64_t i = 0; i < n; ++i) { if (by > 0) (void)sup_hold(t[i].p); else sup_drop(t[i].p); }
}
/* Copies of arrays of rows. */
static inline sup_ai_t *sup_dup_aa(const sup_ai_t *p, int64_t n) {
  sup_ai_t *q = (sup_ai_t *)sup_dup(p, n, sizeof *q, nullptr);
  for (int64_t i = 0; i < n; ++i) q[i].p = (int64_t *)sup_dup(q[i].p, q[i].n, sizeof *q[i].p, nullptr);
  return q;
}
static inline sup_af_t *sup_dup_aaf(const sup_af_t *p, int64_t n) {
  sup_af_t *q = (sup_af_t *)sup_dup(p, n, sizeof *q, nullptr);
  for (int64_t i = 0; i < n; ++i) q[i].p = (double *)sup_dup(q[i].p, q[i].n, sizeof *q[i].p, nullptr);
  return q;
}
/* A general list with the numbers of a typed one. Typed code changes its lists without asking who
   else holds them, so the two share no storage. */
static inline SuperVal sup_box_nums(int kind, const void *p, int64_t n) {
  size_t len = p && n > 0 ? (size_t)n : 0;
  SuperArr *a = super_arr_alloc_kind(kind, len, len);
  if (len) memcpy(super_arr_data(a), p, len * super_arr_width(kind));
  a->soft = 1;
  return super_arr(a);
}
/* A general list over a typed buffer, held once more, for code that only looks at it: whichever side
   writes first makes a copy. Storage that is not counted (a frame's own) is copied right away. */
static inline SuperVal sup_share_nums(int kind, const void *p, int64_t n) {
  size_t len = p && n > 0 ? (size_t)n : 0, w = super_arr_width(kind);
  if (!len || SUP_RC_GET(&SUP_HEAD(p)->rc) < 0) return sup_box_nums(kind, p, n);
  SuperArr *a = (SuperArr *)sup_req_calloc(1, sizeof *a);
  a->rc = 1;
  a->kind = kind;
  a->soft = 1;
  a->len = len;
  a->cap = (size_t)sup_cap(p) / w;
  super_arr_set_data(a, (void *)sup_hold(p));
  return super_arr(a);
}
static inline SuperVal sup_box_ai(const int64_t *p, int64_t n) { return sup_box_nums(2, p, n); }
static inline SuperVal sup_box_af(const double *p, int64_t n) { return sup_box_nums(1, p, n); }
static inline SuperVal sup_share_ai(const int64_t *p, int64_t n) { return sup_share_nums(2, p, n); }
static inline SuperVal sup_share_af(const double *p, int64_t n) { return sup_share_nums(1, p, n); }
/* The same for a list that the caller gives up: a copy only if something else holds it. */
static inline SuperVal sup_give_nums(int kind, const void *p, int64_t n) {
  SuperVal v = p && sup_sole(p) ? sup_share_nums(kind, p, n) : sup_box_nums(kind, p, n);
  sup_drop(p);
  return v;
}
static inline SuperVal sup_give_ai(const int64_t *p, int64_t n) { return sup_give_nums(2, p, n); }
static inline SuperVal sup_give_af(const double *p, int64_t n) { return sup_give_nums(1, p, n); }
static inline SuperVal sup_box_aai(const sup_ai_t *p, int64_t n) {
  size_t len = n > 0 ? (size_t)n : 0;
  SuperArr *a = super_arr_alloc(len);
  for (size_t k = 0; k < len; ++k) a->items[k] = sup_box_ai(p[k].p, p[k].n);
  a->len = len;
  return super_arr(a);
}
static inline SuperVal sup_box_aaf(const sup_af_t *p, int64_t n) {
  size_t len = n > 0 ? (size_t)n : 0;
  SuperArr *a = super_arr_alloc(len);
  for (size_t k = 0; k < len; ++k) a->items[k] = sup_box_af(p[k].p, p[k].n);
  a->len = len;
  return super_arr(a);
}
static inline SuperVal sup_box_astr(const char *const *p, int64_t n) {
  size_t len = n > 0 ? (size_t)n : 0;
  SuperArr *a = super_arr_alloc(len);
  for (size_t k = 0; k < len; ++k) a->items[k] = super_str(p[k] ? sup_hold_text(p[k]) : SUP_LIT(""));
  a->len = len;
  return super_arr(a);
}
static inline SuperVal sup_box_ab(const bool *p, int64_t n) {
  size_t len = n > 0 ? (size_t)n : 0;
  SuperArr *a = super_arr_alloc(len);
  for (size_t k = 0; k < len; ++k) a->items[k] = super_bool(p[k]);
  a->len = len;
  return super_arr(a);
}
/* Lists of numbers of fewer bits, and lists of such lists. */
#define SUP_NARROW(NAME, ROWS, TYPE, KIND, WIDE)                                   \
  static inline SuperVal sup_box_##NAME(const TYPE *p, int64_t n) {                \
    size_t len = p && n > 0 ? (size_t)n : 0;                                       \
    SuperArr *a = super_arr_alloc_kind(KIND, len, len);                            \
    WIDE *to = (WIDE *)super_arr_data(a);                                          \
    for (size_t k = 0; k < len; ++k) to[k] = (WIDE)p[k];                           \
    a->soft = 1;                                                                   \
    return super_arr(a);                                                           \
  }                                                                                \
  typedef struct { TYPE *p; int64_t n; } ROWS##_t;                                 \
  static inline ROWS##_t ROWS##_ld(const ROWS##_t *p, int64_t n, int64_t i) {      \
    return p[sup_ix(i, n)];                                                        \
  }                                                                                \
  static void ROWS##_parts(void *p, int64_t n, int by) {                           \
    ROWS##_t *t = (ROWS##_t *)p;                                                   \
    for (int64_t i = 0; i < n; ++i) {                                              \
      if (by > 0) (void)sup_hold(t[i].p);                                          \
      else sup_drop(t[i].p);                                                       \
    }                                                                              \
  }                                                                                \
  static inline ROWS##_t *ROWS##_dup(const ROWS##_t *p, int64_t n) {               \
    ROWS##_t *q = (ROWS##_t *)sup_dup(p, n, sizeof *q, nullptr);                   \
    for (int64_t i = 0; i < n; ++i)                                                \
      q[i].p = (TYPE *)sup_dup(q[i].p, q[i].n, sizeof *q[i].p, nullptr);           \
    return q;                                                                      \
  }                                                                                \
  static inline SuperVal ROWS##_box(const ROWS##_t *p, int64_t n) {                \
    size_t len = n > 0 ? (size_t)n : 0;                                            \
    SuperArr *a = super_arr_alloc(len);                                            \
    for (size_t k = 0; k < len; ++k) a->items[k] = sup_box_##NAME(p[k].p, p[k].n); \
    a->len = len;                                                                  \
    return super_arr(a);                                                           \
  }                                                                                \
  static inline void ROWS##_row(SupBuf *b, ROWS##_t row) {                         \
    sup_json_##NAME(b, row.p, row.n);                                              \
  }                                                                                \
  SUP_JSON_LIST(ROWS##_json, const ROWS##_t, ROWS##_row)
static inline void sup_json_row_i(SupBuf *b, sup_ai_t row) { sup_json_ai(b, row.p, row.n); }
static inline void sup_json_row_f(SupBuf *b, sup_af_t row) { sup_json_af(b, row.p, row.n); }
SUP_JSON_LIST(sup_json_aai, const sup_ai_t, sup_json_row_i)
SUP_JSON_LIST(sup_json_aaf, const sup_af_t, sup_json_row_f)
SUP_NARROW(ai8, sup_aai8, int8_t, 2, int64_t)
SUP_NARROW(ai16, sup_aai16, int16_t, 2, int64_t)
SUP_NARROW(ai32, sup_aai32, int32_t, 2, int64_t)
SUP_NARROW(au8, sup_aau8, uint8_t, 2, int64_t)
SUP_NARROW(au16, sup_aau16, uint16_t, 2, int64_t)
SUP_NARROW(au32, sup_aau32, uint32_t, 2, int64_t)
SUP_NARROW(af32, sup_aaf32, float, 1, double)
/* Boxed → typed. These take the value over and return storage that nobody else holds. */
static inline const char *sup_unbox_str(SuperVal v) {
  if (v.tag == SUPER_TAG_STR && v.as.s) return v.as.s;
  super_drop(v);
  return SUP_LIT("");
}
/* `__err_text` of a boxed result: the `fail` message (or a plain string), else "". */
static inline const char *sup_err_text_boxed(SuperVal v) {
  if ((v.tag == SUPER_TAG_ERR || v.tag == SUPER_TAG_STR) && v.as.s) return v.as.s;
  super_drop(v);
  return SUP_LIT("");
}
static inline SuperArr *sup_boxed_arr(SuperVal v) {
  return (v.tag == SUPER_TAG_ARR && v.as.arr) ? v.as.arr : nullptr;
}
static inline bool sup_streq(const char *a, const char *b) { return strcmp(a ? a : "", b ? b : "") == 0; }
static inline int sup_strcmp(const char *a, const char *b) { return sup_text_cmp(a, b); }
static inline int64_t sup_str_len(const char *s) {
  if (!s) return 0;
  size_t n = strlen(s), cont = 0;
  const unsigned char *p = (const unsigned char *)s;
  for (size_t i = 0; i < n; ++i) cont += (p[i] & 0xC0) == 0x80;
  return (int64_t)(n - cont);
}
/* Measures `s`. False when it holds U+0000, whose stored form is longer than its text. */
[[gnu::noinline]] static bool sup_measure(const char *s, size_t *n) {
  *n = strlen(s);
  if (sup_nul_seen && memchr(s, 0xC0, *n)) return false;
  sup_measured.s = s;
  sup_measured.n = *n;
  if (*n >= SUP_LONG_TEXT) { sup_long.s = s; sup_long.n = *n; }
  return true;
}
static inline bool sup_is_plain(const char *s, size_t *n) {
  /* A buffer that grew in place has another byte where its end was. */
  if (s && s == sup_measured.s && !s[sup_measured.n]) { *n = sup_measured.n; return true; }
  if (s && s == sup_long.s && !s[sup_long.n]) { *n = sup_measured.n = sup_long.n; sup_measured.s = s; return true; }
  return sup_measure(s ? s : "", n);
}
/* The bytes of `s`, without the end marker; a copy of them lives in the scratch list. */
static inline const char *sup_bytes(const char *s, size_t *n) {
  if (sup_is_plain(s, n)) return s ? s : "";
  return (const char *)sup_raw(s, n);
}
/* Length in bytes. */
static inline int64_t sup_byte_len(const char *s) {
  size_t n;
  unsigned mark = sup_scratch.n;
  (void)sup_bytes(s, &n);
  sup_scratch_to(mark);
  return (int64_t)n;
}
static inline int64_t sup_ord(const char *s) { return sup_code_point(s); }
[[gnu::noinline]] static int64_t sup_byte_at_slow(const char *s, int64_t i) {
  size_t n;
  if (i < 0) return -1;
  unsigned mark = sup_scratch.n;
  const char *p = sup_bytes(s, &n);
  int64_t at = (uint64_t)i < n ? (int64_t)(uint8_t)p[i] : -1;
  sup_scratch_to(mark);
  return at;
}
/* Byte `i`, or -1 outside the string. */
static inline int64_t sup_byte_at(const char *s, int64_t i) {
  if (s == sup_measured.s && (uint64_t)i < sup_measured.n) return (int64_t)(uint8_t)s[i];
  return sup_byte_at_slow(s, i);
}
/* Text of the bytes [lo, hi); "" when the range cuts a character in two. */
static inline const char *sup_byte_slice(const char *s, int64_t lo, int64_t hi) {
  size_t n;
  unsigned mark = sup_scratch.n;
  const char *p = sup_bytes(s, &n);
  size_t a = lo <= 0 ? 0 : (uint64_t)lo > n ? n : (size_t)lo;
  size_t b = hi <= 0 ? 0 : (uint64_t)hi > n ? n : (size_t)hi;
  if (b <= a || ((uint8_t)p[a] & 0xC0) == 0x80 || (b < n && ((uint8_t)p[b] & 0xC0) == 0x80)) {
    sup_scratch_to(mark);
    return SUP_LIT("");
  }
  if (p != s) {
    const char *text = sup_text(p + a, b - a);
    sup_scratch_to(mark);
    return text;
  }
  size_t len = b - a;
  char *o = (char *)sup_new(len + 1);
  memcpy(o, p + a, len);
  o[len] = 0;
  return o;
}
/* First byte index of `q[0..m)` in `p[i..end)`, or -1. */
static inline int64_t sup_find_bytes(const char *p, size_t i, size_t end, const char *q, size_t m) {
  if (m == 0) return -1;
  while (i < end && end - i >= m) {
    const char *hit = (const char *)memchr(p + i, (uint8_t)q[0], end - i - m + 1);
    if (!hit) return -1;
    if (m == 1 || (hit[1] == q[1] && (m == 2 || memcmp(hit, q, m) == 0))) return (int64_t)(hit - p);
    i = (size_t)(hit - p) + 1;
  }
  return -1;
}
/* The functions below take the stored form of both strings unless `s` holds U+0000: a `nd` that
   holds one then has bytes that `s` does not, and never matches. */
[[gnu::noinline]] static int64_t sup_byte_find_raw(const char *s, const char *nd, size_t from, size_t limit) {
  size_t n, m;
  unsigned mark = sup_scratch.n;
  const char *p = (const char *)sup_raw(s, &n), *q = (const char *)sup_raw(nd, &m);
  int64_t at = sup_find_bytes(p, from, limit < n ? limit : n, q, m);
  sup_scratch_to(mark);
  return at;
}
[[gnu::noinline]] static bool sup_byte_eq_raw(const char *s, size_t lo, size_t hi, const char *t) {
  size_t n, m;
  unsigned mark = sup_scratch.n;
  const char *p = (const char *)sup_raw(s, &n), *q = (const char *)sup_raw(t, &m);
  if (hi == SIZE_MAX) hi = lo + m;
  bool same = hi <= n && hi - lo == m && memcmp(p + lo, q, m) == 0;
  sup_scratch_to(mark);
  return same;
}
/* First byte index of `nd` in `s[from..limit)`, or -1. */
static inline int64_t sup_byte_find_sized(const char *s, const char *nd, size_t m, int64_t from, int64_t limit) {
  size_t n, i = from < 0 ? 0 : (size_t)from, end = limit < 0 ? 0 : (size_t)limit;
  if (!s) s = "";
  if (!sup_is_plain(s, &n)) return sup_byte_find_raw(s, nd, i, end);
  return sup_find_bytes(s, i, end < n ? end : n, nd, m);
}
/* The length of `nd` is worked out at the call, where the compiler mostly sees the text. */
[[gnu::always_inline]] static inline int64_t sup_byte_find_limit(const char *s, const char *nd, int64_t from, int64_t limit) {
  if (!nd) nd = "";
  return sup_byte_find_sized(s, nd, strlen(nd), from, limit);
}
[[gnu::always_inline]] static inline int64_t sup_byte_find(const char *s, const char *nd, int64_t from) {
  return sup_byte_find_limit(s, nd, from, INT64_MAX);
}
/* `s[lo..hi)` equals the bytes of `t`. */
static inline bool sup_byte_eq_range(const char *s, int64_t lo, int64_t hi, const char *t) {
  size_t n;
  if (lo < 0 || hi < lo) return false;
  if (!s) s = "";
  if (!t) t = "";
  if (!sup_is_plain(s, &n)) return sup_byte_eq_raw(s, (size_t)lo, (size_t)hi, t);
  size_t m = (size_t)(hi - lo);
  if ((uint64_t)hi > n) return false;
  s += lo;
  if (m > 16) return strncmp(s, t, m) == 0 && !t[m];
  /* `s` has no end marker here, so this stops at the one of `t`. */
  for (size_t i = 0; i < m; i++)
    if (s[i] != t[i]) return false;
  return !t[m];
}
/* `nd` occurs in `s` exactly at byte index `pos`. */
static inline bool sup_byte_match_at(const char *s, const char *nd, int64_t pos) {
  size_t n;
  if (!nd || !nd[0]) return true;
  if (pos < 0) return false;
  if (!s) s = "";
  if (!sup_is_plain(s, &n)) return sup_byte_eq_raw(s, (size_t)pos, SIZE_MAX, nd);
  if ((uint64_t)pos >= n) return false;
  for (const char *p = s + pos; *nd; ++p, ++nd)
    if (*p != *nd) return false;
  return true;
}
/* `a[alo..ahi)` equals `b[blo..bhi)`, byte for byte. */
static inline bool sup_byte_eq_ranges(const char *a, int64_t alo, int64_t ahi,
                                      const char *b, int64_t blo, int64_t bhi) {
  size_t an, bn;
  if (alo < 0 || ahi < alo || blo < 0 || bhi < blo) return false;
  unsigned mark = sup_scratch.n;
  const char *p = sup_bytes(a, &an), *q = a == b ? p : sup_bytes(b, &bn);
  if (a == b) bn = an;
  bool same = (uint64_t)ahi <= an && (uint64_t)bhi <= bn && ahi - alo == bhi - blo
              && memcmp(p + alo, q + blo, (size_t)(ahi - alo)) == 0;
  sup_scratch_to(mark);
  return same;
}
static inline bool sup_high_bytes(const char *s, size_t n) {
  uint8_t high = 0;
  for (size_t i = 0; i < n; ++i) high |= (uint8_t)s[i];
  return high >= 0x80;
}
/* Scalar index of the first `nd` in `s` at/after scalar `start` (negative reads as 0), else -1. */
static inline int64_t sup_str_find(const char *s, const char *nd, int64_t start) {
  if (!nd || !nd[0]) return start;
  if (!s) s = "";
  size_t from = start < 0 ? 0 : (size_t)start, n = strnlen(s, from), more = 0;
  /* Behind `from` ASCII bytes the character index is the byte index. */
  const char *p = n == from && !sup_high_bytes(s, from) ? s + from : sup_utf8_seek(s, (int64_t)from);
  if (!p) return -1;
  const char *h = nd[1] ? strstr(p, nd) : strchr(p, nd[0]);
  if (!h) return -1;
  for (size_t i = 0; i < (size_t)(h - p); ++i) more += ((uint8_t)p[i] & 0xC0) == 0x80;
  return (int64_t)(from + (size_t)(h - p) - more);
}
/* `nd` occurs in `s` exactly at scalar index `pos`. */
static inline bool sup_str_match_at(const char *s, const char *nd, int64_t pos) {
  if (!nd || !nd[0]) return true;
  if (pos < 0) return false;
  const char *p = s ? sup_utf8_seek(s, pos) : (pos ? nullptr : "");
  return p && strncmp(p, nd, strlen(nd)) == 0;
}
static inline int64_t sup_mono_ns(void) {
#if defined(CLOCK_MONOTONIC)
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
#else
  return 0;
#endif
}
static inline const char *sup_cat_ss(const char *a, const char *b) {
  size_t na = a ? strlen(a) : 0, nb = b ? strlen(b) : 0;
  char *o = (char *)sup_new(na + nb + 1);
  if (na) memcpy(o, a, na);
  if (nb) memcpy(o + na, b, nb);
  o[na + nb] = 0;
  return o;
}
/* `*x = *x + p` for a string variable. `*n` is its length in bytes, or -1 when that is not known.
   Text that nobody else holds grows in place. */
static inline void sup_sapp(const char **x, int64_t *n, const char *p, size_t pn) {
  size_t sn = *n >= 0 ? (size_t)*n : *x ? strlen(*x) : 0, need = sn + pn + 1;
  char *o = (char *)*x;
  if (!o || !sup_sole(o)) {
    o = (char *)sup_new(need * 2 < 32 ? 32 : need * 2);
    if (sn) memcpy(o, *x, sn);
    memcpy(o + sn, p, pn);
    sup_drop(*x);
  } else {
    if (need > (size_t)sup_cap(o)) {
      /* `p` may point into the text itself. */
      size_t at = (uintptr_t)p - (uintptr_t)o;
      o = (char *)sup_resize(nullptr, o, sn, need * 2);
      if (at <= sn) p = o + at;
    }
    memmove(o + sn, p, pn);
  }
  o[sn + pn] = 0;
  *x = o;
  *n = (int64_t)(sn + pn);
}
/* The same for a text in a temporary variable. */
static inline void sup_push_text(const char **x, const char *p) {
  int64_t n = *x ? (int64_t)sup_grown_len(*x) : 0;
  sup_sapp(x, &n, p ? p : "", p ? strlen(p) : 0);
  sup_note_grown(*x, (size_t)n);
}
static inline void sup_sapp_s(const char **x, int64_t *n, const char *p) {
  if (!p) p = "";
  sup_sapp(x, n, p, strlen(p));
}
/* Append one character; nothing when `code` is not one. */
static inline void sup_sapp_ascii(const char **x, int64_t *n, int64_t code) {
  char t[5] = { (char)code, 0 };
  if (code > 0 && code < 0x80) { sup_sapp(x, n, t, 1); return; }
  sup_put_char(t, code);
  sup_sapp(x, n, t, strlen(t));
}
/* `s` with the character of the low byte of `code` appended. */
static inline const char *sup_push_ascii(const char *s, int64_t code) {
  char t[5];
  sup_put_char(t, code & 255);
  return sup_cat_ss(s, t);
}
static inline const char *sup_push_i64(const char *s, int64_t v) {
  char t[24];
  size_t k = sup_fmt_i64(t, v);
  size_t sn = s ? strlen(s) : 0;
  char *b = (char *)sup_new(sn + k + 1);
  if (sn) memcpy(b, s, sn);
  memcpy(b + sn, t, k);
  b[sn + k] = 0;
  return b;
}
static inline void sup_sapp_i(const char **x, int64_t *n, int64_t v) {
  char t[24];
  size_t k = sup_fmt_i64(t, v);
  sup_sapp(x, n, t, k);
}
static inline void sup_sapp_f(const char **x, int64_t *n, double v) {
  char t[SUP_F64_TEXT];
  sup_sapp(x, n, t, sup_show_f64(t, v));
}
static inline void sup_sapp_b(const char **x, int64_t *n, bool v) {
  sup_sapp(x, n, v ? "true" : "false", v ? 4 : 5);
}
/* String builder. Its handle is its address as an integer, with the number of its use in the top
   bits: the memory of one that has ended serves the next one. */
typedef struct SupSb { char *p; size_t n, c, nuls; uint8_t flags; uint16_t use; struct SupSb *next; } SupSb;
#define SUP_SB_FIXED 1u  /* never grows: text past the capacity is dropped */
#define SUP_SB_SLACK 8 /* a character that starts inside the capacity may end past it */
static _Thread_local SupSb *sup_sb_spare, *sup_sb_spent;
static inline SupSb *sup_sb_at(int64_t h) {
  SupSb *b = (SupSb *)(uintptr_t)((uint64_t)h & 0xFFFFFFFFFFFF);
  return b && b->use == (uint64_t)h >> 48 ? b : nullptr;
}
static int64_t sup_sb_start(size_t room, size_t cap, uint8_t flags) {
  SupSb *b = sup_sb_spare;
  if (b) sup_sb_spare = b->next;
  else if (!(b = (SupSb *)calloc(1, sizeof *b))) sup_oom();
  SupHead *h = (SupHead *)malloc(sizeof(SupHead) + room);
  if (!h) sup_oom();
  *b = (SupSb){ .p = (char *)sup_block(h, room), .c = cap, .flags = flags, .use = b->use };
  b->p[0] = 0;
  return (int64_t)((uint64_t)(uintptr_t)b | (uint64_t)b->use << 48);
}
/* Room for `need` more bytes and the end marker in a growable builder. */
static inline void sup_sb_ensure(SupSb *b, size_t need) {
  if (b->n + need + 1 <= b->c) return;
  size_t cap = b->n + need + 1;
  if (cap < b->c * 2) cap = b->c * 2;
  b->p = (char *)sup_resize(nullptr, b->p, b->n + 1, cap);
  b->c = cap;
}
static inline int64_t sup_sb_new(int64_t cap0) {
  size_t cap = cap0 > 64 ? (size_t)cap0 : 64;
  return sup_sb_start(cap, cap, 0);
}
/* Builder that holds `cap0` bytes, at least 64. */
static inline int64_t sup_sb_stack(int64_t cap0) {
  size_t cap = cap0 > 64 ? (size_t)cap0 : 64;
  return sup_sb_start(cap + SUP_SB_SLACK, cap + 1, SUP_SB_FIXED);
}
[[gnu::noinline]] static void sup_sb_put_slow(SupSb *b, const char *s, size_t pn) {
  if (b->flags & SUP_SB_FIXED) {
    size_t room = b->n + 1 < b->c ? b->c - 1 - b->n : 0;
    if (pn > room) {
      pn = room;
      if (((uint8_t)s[pn] & 0xC0) == 0x80) {
        /* The cut goes through a character: every byte becomes one of its own. */
        char t[5];
        char *cut = (char *)malloc(pn * 2 + 1);
        if (!cut) sup_oom();
        size_t m = 0;
        for (size_t i = 0; i < pn; ++i) {
          sup_put_char(t, (uint8_t)s[i]);
          size_t k = strlen(t);
          if (b->n + m + k + 1 > b->c + SUP_SB_SLACK) break;
          memcpy(cut + m, t, k);
          m += k;
        }
        memcpy(b->p + b->n, cut, m);
        b->n += m;
        b->p[b->n] = 0;
        free(cut);
        return;
      }
    }
  } else {
    sup_sb_ensure(b, pn);
  }
  if (!pn) return;
  memcpy(b->p + b->n, s, pn);
  b->n += pn;
  b->p[b->n] = 0;
}
static inline void sup_sb_litn(int64_t h, const char *s, size_t pn) {
  SupSb *b = sup_sb_at(h);
  if (!b || !s) return;
  if (sup_nul_seen)
    for (size_t i = 0; i < pn; ++i) b->nuls += (uint8_t)s[i] == 0xC0;
  if (b->n + pn + 1 <= b->c) {
    memcpy(b->p + b->n, s, pn);
    b->n += pn;
    b->p[b->n] = 0;
    return;
  }
  sup_sb_put_slow(b, s, pn);
}
static inline void sup_sb_lit(int64_t h, const char *s) {
  if (s) sup_sb_litn(h, s, strlen(s));
}
/* The character of the low byte of `code`. */
static inline void sup_sb_ascii(int64_t h, int64_t code) {
  SupSb *b = sup_sb_at(h);
  if (!b) return;
  uint8_t ch = (uint8_t)code;
  if (ch - 1u < 0x7Fu && b->n + 2 <= b->c) {
    b->p[b->n++] = (char)ch;
    b->p[b->n] = 0;
    return;
  }
  char t[5];
  sup_put_char(t, ch);
  if (!(b->flags & SUP_SB_FIXED)) { sup_sb_litn(h, t, strlen(t)); return; }
  if (b->n + 1 >= b->c) return;
  b->nuls += ch == 0;
  for (size_t i = 0; t[i]; ++i) b->p[b->n++] = t[i];
  b->p[b->n] = 0;
}
static inline void sup_sb_i64(int64_t h, int64_t v) {
  SupSb *b = sup_sb_at(h);
  if (!b) return;
  if (b->n + 24 <= b->c) {
    b->n += sup_fmt_i64(b->p + b->n, v);
    return;
  }
  char t[24];
  size_t k = sup_fmt_i64(t, v);
  sup_sb_litn(h, t, k);
}
static inline void sup_sb_set(int64_t h, int64_t i, int64_t code) {
  SupSb *b = sup_sb_at(h);
  uint8_t ch = (uint8_t)code;
  if (!b || i < 0 || (uint64_t)i >= b->n || ch == 0 || ch >= 0x80 || (uint8_t)b->p[i] >= 0x80) return;
  b->p[i] = (char)ch;
}
static inline int64_t sup_sb_len(int64_t h) {
  SupSb *b = sup_sb_at(h);
  return b ? (int64_t)(b->n - b->nuls) : 0;
}
static inline void sup_sb_clear(int64_t h) {
  SupSb *b = sup_sb_at(h);
  if (!b) return;
  b->n = b->nuls = 0;
  b->p[0] = 0;
}
static inline void sup_sb_cat(int64_t dst, int64_t src) {
  SupSb *s = sup_sb_at(src);
  if (!s) return;
  if (dst == src) {
    if (!(s->flags & SUP_SB_FIXED)) sup_sb_ensure(s, s->n);
  }
  sup_sb_litn(dst, s->p, s->n);
}
static inline const char *sup_sb_copy(const SupSb *b) {
  char *o = (char *)sup_new(b->n + 1);
  return (const char *)memcpy(o, b->p, b->n + 1);
}
/* The text so far. */
static inline const char *sup_sb_cstr(int64_t h) {
  SupSb *b = sup_sb_at(h);
  return b ? sup_sb_copy(b) : SUP_LIT("");
}
/* Its handles are of no use from here on. */
static inline void sup_sb_end(SupSb *b) {
  b->p = nullptr;
  /* After so many uses its first handles would fit again. */
  SupSb **list = ++b->use == UINT16_MAX ? &sup_sb_spent : &sup_sb_spare;
  b->next = *list;
  *list = b;
}
/* The builder goes out of scope, finished or not. */
static inline void sup_sb_free(int64_t h) {
  SupSb *b = sup_sb_at(h);
  if (!b) return;
  sup_drop(b->p);
  sup_sb_end(b);
}
/* The text; a growable builder ends here, a fixed one starts over. */
static inline const char *sup_sb_finish(int64_t h) {
  SupSb *b = sup_sb_at(h);
  if (!b) return SUP_LIT("");
  const char *r = b->p;
  if (b->flags & SUP_SB_FIXED) {
    r = sup_sb_copy(b);
    sup_sb_clear(h);
    return r;
  }
  sup_sb_end(b);
  return r;
}
static inline const char *sup_cat_si(const char *a, int64_t v) { char t[24]; sup_fmt_i64(t, v); return sup_cat_ss(a, t); }
static inline const char *sup_cat_sf(const char *a, double v) { char t[SUP_F64_TEXT]; sup_show_f64(t, v); return sup_cat_ss(a, t); }
static inline const char *sup_cat_sb(const char *a, bool v) { return sup_cat_ss(a, v ? "true" : "false"); }
static inline const char *sup_cat_is(int64_t v, const char *b) { char t[24]; sup_fmt_i64(t, v); return sup_cat_ss(t, b); }
static inline const char *sup_cat_fs(double v, const char *b) { char t[SUP_F64_TEXT]; sup_show_f64(t, v); return sup_cat_ss(t, b); }
static inline const char *sup_cat_bs(bool v, const char *b) { return sup_cat_ss(v ? "true" : "false", b); }
"#;

/// Boxed → unboxed scalar arrays. They call boxed-runtime converters, so they are emitted
/// with the struct bridges (after the runtime) rather than in the shared prelude header.
const UNBOX_ARR_HELPERS: &str = r#"static inline int64_t *sup_unbox_ai(SuperVal v, int64_t *n) {
  SuperArr *a = sup_boxed_arr(v);
  *n = a ? (int64_t)a->len : 0;
  if (!a) { super_drop(v); return nullptr; }
  if (a->kind == 2) {
    a = super_arr_own(a);
    int64_t *data = (int64_t *)(void *)sup_hold(a->i64s);
    super_drop(super_arr(a));
    return data;
  }
  int64_t *p = (int64_t *)sup_new((a->len ? a->len : 1) * sizeof *p);
  for (size_t k = 0; k < a->len; ++k) p[k] = a->kind == 1 ? sup_to_i64(a->f64s[k]) : super_as_i(a->items[k]);
  super_drop(v);
  return p;
}
static inline double *sup_unbox_af(SuperVal v, int64_t *n) {
  SuperArr *a = sup_boxed_arr(v);
  *n = a ? (int64_t)a->len : 0;
  if (!a) { super_drop(v); return nullptr; }
  if (a->kind == 1) {
    a = super_arr_own(a);
    double *data = (double *)(void *)sup_hold(a->f64s);
    super_drop(super_arr(a));
    return data;
  }
  double *p = (double *)sup_new((a->len ? a->len : 1) * sizeof *p);
  for (size_t k = 0; k < a->len; ++k) p[k] = a->kind == 2 ? (double)a->i64s[k] : super_as_f(a->items[k]);
  super_drop(v);
  return p;
}
/* The same for somebody who only reads it. */
static inline int64_t *sup_lend_ai(SuperVal v, int64_t *n) {
  SuperArr *a = sup_boxed_arr(v);
  if (!a || a->kind != 2) return sup_unbox_ai(super_clone(v), n);
  *n = (int64_t)a->len;
  return (int64_t *)(void *)sup_hold(a->i64s);
}
static inline double *sup_lend_af(SuperVal v, int64_t *n) {
  SuperArr *a = sup_boxed_arr(v);
  if (!a || a->kind != 1) return sup_unbox_af(super_clone(v), n);
  *n = (int64_t)a->len;
  return (double *)(void *)sup_hold(a->f64s);
}
#define SUP_UNBOX_NARROW(NAME, TYPE, FROM, WIDE, STORE)                            \
  static inline TYPE *sup_unbox_##NAME(SuperVal v, int64_t *n) {                   \
    WIDE *from = sup_unbox_##FROM(v, n);                                           \
    TYPE *p = (TYPE *)sup_room(*n, sizeof *p);                                     \
    for (int64_t k = 0; k < *n; ++k) p[k] = STORE(from[k]);                        \
    sup_drop(from);                                                                \
    return p;                                                                      \
  }
SUP_UNBOX_NARROW(ai8, int8_t, ai, int64_t, sup_fit_i8)
SUP_UNBOX_NARROW(ai16, int16_t, ai, int64_t, sup_fit_i16)
SUP_UNBOX_NARROW(ai32, int32_t, ai, int64_t, sup_fit_i32)
SUP_UNBOX_NARROW(au8, uint8_t, ai, int64_t, sup_fit_u8)
SUP_UNBOX_NARROW(au16, uint16_t, ai, int64_t, sup_fit_u16)
SUP_UNBOX_NARROW(au32, uint32_t, ai, int64_t, sup_fit_u32)
SUP_UNBOX_NARROW(af32, float, af, double, (float))
"#;

const UNBOXED_PRELUDE_TAIL: &str = r#"
/* One-character string; "" when `c` is not a character. */
static inline const char *sup_chr(int64_t c) {
  if (c > 0 && c < 0x80) return sup_ascii[c].text;
  char *o = (char *)sup_new(5);
  sup_put_char(o, c);
  return o;
}
static inline int64_t sup_crc32_str(const char *s) {
  size_t n;
  unsigned mark = sup_scratch.n;
  const uint8_t *p = sup_raw(s, &n);
  int64_t crc = sup_crc32_raw(p, n);
  sup_scratch_to(mark);
  return crc;
}
/* CRC-32 of `data[lo..hi)`, as much of it as there is. */
static int64_t sup_crc32_i64_range(const int64_t *data, int64_t len, int64_t lo, int64_t hi) {
  uint32_t crc = ~0u;
  if (hi > len) hi = len;
  for (int64_t at = lo < 0 ? 0 : lo; at < hi;) {
    uint8_t part[1024];
    int n = 0;
    while (n < 1024 && at < hi) part[n++] = (uint8_t)data[at++];
    crc = sup_crc32_more(crc, part, (size_t)n);
  }
  return (int64_t)~crc;
}
static inline int64_t sup_crc32_u8_range(const uint8_t *data, int64_t len, int64_t lo, int64_t hi) {
  if (lo < 0) lo = 0;
  if (hi > len) hi = len;
  return lo < hi ? sup_crc32_raw(data + lo, (size_t)(hi - lo)) : 0;
}
/* FIPS 180-4 SHA-256 + RFC 2104 HMAC — host `sys_sha256` / `sys_hmac_sha256` (lowercase hex). */
static inline uint32_t sup_rotr32(uint32_t x, int n) { return (x >> n) | (x << (32 - n)); }
#if defined(__SHA__) && (defined(__x86_64__) || defined(__i386__) || defined(_M_X64))
#include <immintrin.h>
/* Public-domain Intel SHA-NI compress (Jeffrey Walton / Intel / miTLS). */
static void sup_sha256_compress(uint32_t *restrict state, const uint8_t *restrict data) {
  __m128i STATE0, STATE1, MSG, TMP, MSG0, MSG1, MSG2, MSG3, ABEF_SAVE, CDGH_SAVE;
  const __m128i MASK = _mm_set_epi64x(0x0c0d0e0f08090a0bULL, 0x0405060700010203ULL);
  TMP = _mm_loadu_si128((const __m128i *)&state[0]);
  STATE1 = _mm_loadu_si128((const __m128i *)&state[4]);
  TMP = _mm_shuffle_epi32(TMP, 0xB1);
  STATE1 = _mm_shuffle_epi32(STATE1, 0x1B);
  STATE0 = _mm_alignr_epi8(TMP, STATE1, 8);
  STATE1 = _mm_blend_epi16(STATE1, TMP, 0xF0);
  ABEF_SAVE = STATE0; CDGH_SAVE = STATE1;
  MSG = _mm_loadu_si128((const __m128i *)(data + 0));
  MSG0 = _mm_shuffle_epi8(MSG, MASK);
  MSG = _mm_add_epi32(MSG0, _mm_set_epi64x(0xE9B5DBA5B5C0FBCFULL, 0x71374491428A2F98ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG1 = _mm_loadu_si128((const __m128i *)(data + 16));
  MSG1 = _mm_shuffle_epi8(MSG1, MASK);
  MSG = _mm_add_epi32(MSG1, _mm_set_epi64x(0xAB1C5ED5923F82A4ULL, 0x59F111F13956C25BULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG0 = _mm_sha256msg1_epu32(MSG0, MSG1);
  MSG2 = _mm_loadu_si128((const __m128i *)(data + 32));
  MSG2 = _mm_shuffle_epi8(MSG2, MASK);
  MSG = _mm_add_epi32(MSG2, _mm_set_epi64x(0x550C7DC3243185BEULL, 0x12835B01D807AA98ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG1 = _mm_sha256msg1_epu32(MSG1, MSG2);
  MSG3 = _mm_loadu_si128((const __m128i *)(data + 48));
  MSG3 = _mm_shuffle_epi8(MSG3, MASK);
  MSG = _mm_add_epi32(MSG3, _mm_set_epi64x(0xC19BF1749BDC06A7ULL, 0x80DEB1FE72BE5D74ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG3, MSG2, 4);
  MSG0 = _mm_add_epi32(MSG0, TMP);
  MSG0 = _mm_sha256msg2_epu32(MSG0, MSG3);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG2 = _mm_sha256msg1_epu32(MSG2, MSG3);
  MSG = _mm_add_epi32(MSG0, _mm_set_epi64x(0x240CA1CC0FC19DC6ULL, 0xEFBE4786E49B69C1ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG0, MSG3, 4);
  MSG1 = _mm_add_epi32(MSG1, TMP);
  MSG1 = _mm_sha256msg2_epu32(MSG1, MSG0);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG3 = _mm_sha256msg1_epu32(MSG3, MSG0);
  MSG = _mm_add_epi32(MSG1, _mm_set_epi64x(0x76F988DA5CB0A9DCULL, 0x4A7484AA2DE92C6FULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG1, MSG0, 4);
  MSG2 = _mm_add_epi32(MSG2, TMP);
  MSG2 = _mm_sha256msg2_epu32(MSG2, MSG1);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG0 = _mm_sha256msg1_epu32(MSG0, MSG1);
  MSG = _mm_add_epi32(MSG2, _mm_set_epi64x(0xBF597FC7B00327C8ULL, 0xA831C66D983E5152ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG2, MSG1, 4);
  MSG3 = _mm_add_epi32(MSG3, TMP);
  MSG3 = _mm_sha256msg2_epu32(MSG3, MSG2);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG1 = _mm_sha256msg1_epu32(MSG1, MSG2);
  MSG = _mm_add_epi32(MSG3, _mm_set_epi64x(0x1429296706CA6351ULL, 0xD5A79147C6E00BF3ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG3, MSG2, 4);
  MSG0 = _mm_add_epi32(MSG0, TMP);
  MSG0 = _mm_sha256msg2_epu32(MSG0, MSG3);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG2 = _mm_sha256msg1_epu32(MSG2, MSG3);
  MSG = _mm_add_epi32(MSG0, _mm_set_epi64x(0x53380D134D2C6DFCULL, 0x2E1B213827B70A85ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG0, MSG3, 4);
  MSG1 = _mm_add_epi32(MSG1, TMP);
  MSG1 = _mm_sha256msg2_epu32(MSG1, MSG0);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG3 = _mm_sha256msg1_epu32(MSG3, MSG0);
  MSG = _mm_add_epi32(MSG1, _mm_set_epi64x(0x92722C8581C2C92EULL, 0x766A0ABB650A7354ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG1, MSG0, 4);
  MSG2 = _mm_add_epi32(MSG2, TMP);
  MSG2 = _mm_sha256msg2_epu32(MSG2, MSG1);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG0 = _mm_sha256msg1_epu32(MSG0, MSG1);
  MSG = _mm_add_epi32(MSG2, _mm_set_epi64x(0xC76C51A3C24B8B70ULL, 0xA81A664BA2BFE8A1ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG2, MSG1, 4);
  MSG3 = _mm_add_epi32(MSG3, TMP);
  MSG3 = _mm_sha256msg2_epu32(MSG3, MSG2);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG1 = _mm_sha256msg1_epu32(MSG1, MSG2);
  MSG = _mm_add_epi32(MSG3, _mm_set_epi64x(0x106AA070F40E3585ULL, 0xD6990624D192E819ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG3, MSG2, 4);
  MSG0 = _mm_add_epi32(MSG0, TMP);
  MSG0 = _mm_sha256msg2_epu32(MSG0, MSG3);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG2 = _mm_sha256msg1_epu32(MSG2, MSG3);
  MSG = _mm_add_epi32(MSG0, _mm_set_epi64x(0x34B0BCB52748774CULL, 0x1E376C0819A4C116ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG0, MSG3, 4);
  MSG1 = _mm_add_epi32(MSG1, TMP);
  MSG1 = _mm_sha256msg2_epu32(MSG1, MSG0);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG3 = _mm_sha256msg1_epu32(MSG3, MSG0);
  MSG = _mm_add_epi32(MSG1, _mm_set_epi64x(0x682E6FF35B9CCA4FULL, 0x4ED8AA4A391C0CB3ULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG1, MSG0, 4);
  MSG2 = _mm_add_epi32(MSG2, TMP);
  MSG2 = _mm_sha256msg2_epu32(MSG2, MSG1);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG = _mm_add_epi32(MSG2, _mm_set_epi64x(0x8CC7020884C87814ULL, 0x78A5636F748F82EEULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  TMP = _mm_alignr_epi8(MSG2, MSG1, 4);
  MSG3 = _mm_add_epi32(MSG3, TMP);
  MSG3 = _mm_sha256msg2_epu32(MSG3, MSG2);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  MSG = _mm_add_epi32(MSG3, _mm_set_epi64x(0xC67178F2BEF9A3F7ULL, 0xA4506CEB90BEFFFAULL));
  STATE1 = _mm_sha256rnds2_epu32(STATE1, STATE0, MSG);
  MSG = _mm_shuffle_epi32(MSG, 0x0E);
  STATE0 = _mm_sha256rnds2_epu32(STATE0, STATE1, MSG);
  STATE0 = _mm_add_epi32(STATE0, ABEF_SAVE);
  STATE1 = _mm_add_epi32(STATE1, CDGH_SAVE);
  TMP = _mm_shuffle_epi32(STATE0, 0x1B);
  STATE1 = _mm_shuffle_epi32(STATE1, 0xB1);
  STATE0 = _mm_blend_epi16(TMP, STATE1, 0xF0);
  STATE1 = _mm_alignr_epi8(STATE1, TMP, 8);
  _mm_storeu_si128((__m128i *)&state[0], STATE0);
  _mm_storeu_si128((__m128i *)&state[4], STATE1);
}
#else
static void sup_sha256_compress(uint32_t *restrict h, const uint8_t *restrict block) {
  static const uint32_t K[64] = {
    0x428a2f98u,0x71374491u,0xb5c0fbcfu,0xe9b5dba5u,0x3956c25bu,0x59f111f1u,0x923f82a4u,0xab1c5ed5u,
    0xd807aa98u,0x12835b01u,0x243185beu,0x550c7dc3u,0x72be5d74u,0x80deb1feu,0x9bdc06a7u,0xc19bf174u,
    0xe49b69c1u,0xefbe4786u,0x0fc19dc6u,0x240ca1ccu,0x2de92c6fu,0x4a7484aau,0x5cb0a9dcu,0x76f988dau,
    0x983e5152u,0xa831c66du,0xb00327c8u,0xbf597fc7u,0xc6e00bf3u,0xd5a79147u,0x06ca6351u,0x14292967u,
    0x27b70a85u,0x2e1b2138u,0x4d2c6dfcu,0x53380d13u,0x650a7354u,0x766a0abbu,0x81c2c92eu,0x92722c85u,
    0xa2bfe8a1u,0xa81a664bu,0xc24b8b70u,0xc76c51a3u,0xd192e819u,0xd6990624u,0xf40e3585u,0x106aa070u,
    0x19a4c116u,0x1e376c08u,0x2748774cu,0x34b0bcb5u,0x391c0cb3u,0x4ed8aa4au,0x5b9cca4fu,0x682e6ff3u,
    0x748f82eeu,0x78a5636fu,0x84c87814u,0x8cc70208u,0x90befffau,0xa4506cebu,0xbef9a3f7u,0xc67178f2u};
  uint32_t w[64];
  for (int i = 0; i < 16; i++)
    w[i] = ((uint32_t)block[i*4] << 24) | ((uint32_t)block[i*4+1] << 16) |
           ((uint32_t)block[i*4+2] << 8) | (uint32_t)block[i*4+3];
  for (int i = 16; i < 64; i++) {
    uint32_t s0 = sup_rotr32(w[i-15], 7) ^ sup_rotr32(w[i-15], 18) ^ (w[i-15] >> 3);
    uint32_t s1 = sup_rotr32(w[i-2], 17) ^ sup_rotr32(w[i-2], 19) ^ (w[i-2] >> 10);
    w[i] = w[i-16] + s0 + w[i-7] + s1;
  }
  uint32_t a=h[0],b=h[1],c=h[2],d=h[3],e=h[4],f=h[5],g=h[6],hh=h[7];
  for (int i = 0; i < 64; i++) {
    uint32_t S1 = sup_rotr32(e, 6) ^ sup_rotr32(e, 11) ^ sup_rotr32(e, 25);
    uint32_t ch = (e & f) ^ ((~e) & g);
    uint32_t t1 = hh + S1 + ch + K[i] + w[i];
    uint32_t S0 = sup_rotr32(a, 2) ^ sup_rotr32(a, 13) ^ sup_rotr32(a, 22);
    uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
    uint32_t t2 = S0 + maj;
    hh=g; g=f; f=e; e=d+t1; d=c; c=b; b=a; a=t1+t2;
  }
  h[0]+=a; h[1]+=b; h[2]+=c; h[3]+=d; h[4]+=e; h[5]+=f; h[6]+=g; h[7]+=hh;
}
#endif
/* The bytes of a number, the highest first. */
static inline void sup_put_high_first(uint8_t *out, uint64_t v, int bytes) {
#if __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
  v = __builtin_bswap64(v) >> (64 - 8 * bytes);
  memcpy(out, &v, (size_t)bytes);
#else
  memcpy(out, (const uint8_t *)&v + 8 - bytes, (size_t)bytes);
#endif
}
/* Continue SHA-256 from a midstate that already absorbed `prior` bytes; write digest to `out`. */
static void sup_sha256_finish_from(uint32_t h[8], const uint8_t *msg, size_t len, size_t prior,
                                   uint8_t out[32]) {
  uint8_t last[128] = {0};
  uint64_t bits = (uint64_t)(prior + len) * 8ull;
  for (; len >= 64; msg += 64, len -= 64) sup_sha256_compress(h, msg);
  size_t end = len < 56 ? 64 : 128;
  if (len) memcpy(last, msg, len);
  last[len] = 0x80;
  sup_put_high_first(last + end - 8, bits, 8);
  for (size_t at = 0; at < end; at += 64) sup_sha256_compress(h, last + at);
  for (int i = 0; i < 8; i++) sup_put_high_first(out + i * 4, h[i], 4);
}
static void sup_sha256_raw(const uint8_t *msg, size_t len, uint8_t out[32]) {
  uint32_t h[8] = {0x6a09e667u,0xbb67ae85u,0x3c6ef372u,0xa54ff53au,
                   0x510e527fu,0x9b05688cu,0x1f83d9abu,0x5be0cd19u};
  sup_sha256_finish_from(h, msg, len, 0, out);
}
static inline void sup_hex32(const uint8_t *d, char *o) {
  static const char *H = "0123456789abcdef";
  for (int i = 0; i < 32; i++) { o[i*2] = H[d[i] >> 4]; o[i*2+1] = H[d[i] & 15]; }
  o[64] = 0;
}
static inline const char *sup_sha256_hex(const char *s) {
  uint8_t dig[32];
  const char *p = s ? s : "";
  sup_sha256_raw((const uint8_t *)p, strlen(p), dig);
  char *o = (char *)sup_new(65);
  sup_hex32(dig, o);
  return o;
}
/* The low bytes of `n` numbers. */
static inline uint8_t *sup_low_bytes(const int64_t *numbers, int64_t n) {
  uint8_t *out = (uint8_t *)sup_room(n, 1);
  for (int64_t i = 0; i < n; i++) out[i] = (uint8_t)numbers[i];
  return out;
}
/* SHA-256 of `data[lo..hi)`, as much of it as there is. */
static void sup_sha256_part(const uint8_t *data, int64_t n, int64_t lo, int64_t hi, uint8_t out[32]) {
  if (hi > n) hi = n;
  if (hi < 0) hi = 0;
  if (lo < 0) lo = 0;
  if (lo > hi) lo = hi;
  sup_sha256_raw(data ? data + lo : (const uint8_t *)"", (size_t)(hi - lo), out);
}
static inline uint8_t *sup_sha256_u8_range(const uint8_t *data, int64_t n, int64_t lo, int64_t hi,
                                           int64_t *ret_len) {
  uint8_t digest[32];
  sup_sha256_part(data, n, lo, hi, digest);
  uint8_t *out = (uint8_t *)sup_new(32);
  memcpy(out, digest, 32);
  *ret_len = 32;
  return out;
}
/* Two hex digits for each byte. */
static inline const char *sup_sha2_hex_of(const uint8_t *bytes, int64_t n) {
  char *o = (char *)sup_new((size_t)(n > 0 ? n : 0) * 2 + 1);
  char *at = o;
  for (int64_t i = 0; i < n; i++) {
    *at++ = "0123456789abcdef"[bytes[i] >> 4];
    *at++ = "0123456789abcdef"[bytes[i] & 15];
  }
  *at = 0;
  return o;
}
/* HMAC-SHA256 of `msg` into `mac`. Works out the two states that depend on the key only when the key
   is another one than the last time, which saves half of the work for a short message. */
static void sup_hmac_sha256(const uint8_t *key, size_t klen, const uint8_t *msg, size_t mlen, uint8_t mac[32]) {
  static const uint32_t start[8] = {
      0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au, 0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
  static _Thread_local uint8_t last[64];
  static _Thread_local bool ready;
  static _Thread_local uint32_t inner[8], outer[8];
  uint8_t block[64] = {0}, pad[64];
  if (klen > 64) sup_sha256_raw(key, klen, block);
  else if (klen) memcpy(block, key, klen);
  if (!ready || memcmp(block, last, 64) != 0) {
    memcpy(last, block, 64);
    memcpy(inner, start, sizeof start);
    memcpy(outer, start, sizeof start);
    for (int i = 0; i < 64; i++) pad[i] = block[i] ^ 0x36;
    sup_sha256_compress(inner, pad);
    for (int i = 0; i < 64; i++) pad[i] = block[i] ^ 0x5c;
    sup_sha256_compress(outer, pad);
    ready = true;
  }
  if (!msg) msg = (const uint8_t *)"";
  uint32_t h[8];
  uint8_t digest[32];
  memcpy(h, inner, sizeof h);
  sup_sha256_finish_from(h, msg, mlen, 64, digest);
  memcpy(h, outer, sizeof h);
  sup_sha256_finish_from(h, digest, 32, 64, mac);
}
static inline const char *sup_hmac_sha256_hex(const char *key, const char *msg) {
  uint8_t mac[32];
  key = key ? key : "", msg = msg ? msg : "";
  sup_hmac_sha256((const uint8_t *)key, strlen(key), (const uint8_t *)msg, strlen(msg), mac);
  char *o = (char *)sup_new(65);
  sup_hex32(mac, o);
  return o;
}
static inline uint8_t *sup_hmac_sha256_u8(const uint8_t *key, int64_t kn,
                                         const uint8_t *msg, int64_t mn, int64_t *ret_len) {
  uint8_t *out = (uint8_t *)sup_new(32);
  sup_hmac_sha256(key, (size_t)kn, msg, (size_t)mn, out);
  *ret_len = 32;
  return out;
}
/* HMAC-SHA256 of the part `msg[lo..hi)`, as much of it as there is. */
static void sup_hmac_sha256_part(const uint8_t *key, int64_t kn, const char *msg, int64_t lo, int64_t hi,
                                 uint8_t mac[32]) {
  msg = msg ? msg : "";
  int64_t size = sup_byte_len(msg);
  if (hi > size) hi = size;
  if (hi < 0) hi = 0;
  if (lo < 0) lo = 0;
  if (lo > hi) lo = hi;
  sup_hmac_sha256(key, (size_t)kn, (const uint8_t *)msg + lo, (size_t)(hi - lo), mac);
}
static inline uint8_t *sup_hmac_sha256_text(const uint8_t *key, int64_t kn, const char *msg, int64_t lo, int64_t hi,
                                           int64_t *ret_len) {
  uint8_t *out = (uint8_t *)sup_new(32);
  sup_hmac_sha256_part(key, kn, msg, lo, hi, out);
  *ret_len = 32;
  return out;
}
/* Are the first `count` bytes of a code the hexadecimal digits at `text[at..]`? The time does not
   depend on where they differ. */
static bool sup_hex_is(const uint8_t *code, int64_t size, int64_t count, const char *text, int64_t at) {
  /* No code is longer than that of SHA-512. */
  if (!text || count < 0 || at < 0 || count > size || count > 64) return false;
  int64_t length = sup_byte_len(text);
  if (at > length || 2 * count > length - at) return false;
  unsigned differ = 0;
  for (int64_t i = 0; i < 2 * count; i++) {
    unsigned digit = i & 1 ? code[i / 2] & 15u : code[i / 2] >> 4;
    differ |= (digit + '0' + (((9u - digit) >> 8) & 39u)) ^ (uint8_t)text[at + i];
  }
  return differ == 0;
}
/* The code of a part of a text, compared with the digits in another text. */
static bool sup_hmac_sha256_is(const uint8_t *key, int64_t kn, const char *msg, int64_t lo, int64_t hi,
                               int64_t count, const char *text, int64_t at) {
  if (!msg) return false;
  uint8_t mac[32];
  sup_hmac_sha256_part(key, kn, msg, lo, hi, mac);
  return sup_hex_is(mac, sizeof mac, count, text, at);
}
/* CRC-32 of what a text builder holds. */
static inline int64_t sup_crc32_sb(int64_t h) {
  SupSb *b = sup_sb_at(h);
  return b && b->p && b->n > 0 ? sup_crc32_raw((const uint8_t *)b->p, (size_t)b->n) : 0;
}

/* Merge the sorted runs a[lo..mid) and a[mid..hi). Only the first is moved away: what is written
   never overtakes what is still to be read of the second. */
static inline void sup_i64_merge(int64_t *a, int64_t an, int64_t tn,
                                 int64_t lo, int64_t mid, int64_t hi) {
  if (lo < 0) lo = 0;
  if (mid < 0) mid = 0;
  if (hi > an || hi > tn || lo >= mid || mid >= hi) return;
  int64_t few[256], n = mid - lo;
  int64_t *run = few;
  if (n > 256 && !(run = (int64_t *)malloc((size_t)n * sizeof *run))) sup_oom();
  memcpy(run, a + lo, (size_t)n * sizeof *run);
  int64_t i = 0, j = mid, k = lo;
  while (i < n && j < hi) a[k++] = (run[i] <= a[j]) ? run[i++] : a[j++];
  while (i < n) a[k++] = run[i++];
  if (run != few) free(run);
}
/* Dense gather: dst[i] ← src[idx[i]] (clamped; OOB → 0). */
static inline void sup_i64_gather(int64_t *restrict dst, int64_t dn, int64_t *restrict src, int64_t sn,
                                  int64_t *restrict idx, int64_t in) {
  int64_t n = dn < in ? dn : in;
  for (int64_t i = 0; i < n; ++i) {
    int64_t j = idx[i];
    dst[i] = (j >= 0 && j < sn) ? src[j] : 0;
  }
}
/* take_dense: idx guaranteed in-range — no OOB branch. */
static inline void sup_i64_gather_dense(int64_t *restrict dst, int64_t dn, int64_t *restrict src, int64_t sn,
                                        int64_t *restrict idx, int64_t in) {
  (void)sn;
  int64_t n = dn < in ? dn : in;
  for (int64_t i = 0; i < n; ++i) dst[i] = src[idx[i]];
}
static inline void sup_f64_gather(double *restrict dst, int64_t dn, double *restrict src, int64_t sn,
                                  int64_t *restrict idx, int64_t in) {
  int64_t n = dn < in ? dn : in;
  for (int64_t i = 0; i < n; ++i) {
    int64_t j = idx[i];
    dst[i] = (j >= 0 && j < sn) ? src[j] : 0.0;
  }
}
static inline void sup_f64_gather_dense(double *restrict dst, int64_t dn, double *restrict src, int64_t sn,
                                        int64_t *restrict idx, int64_t in) {
  (void)sn;
  int64_t n = dn < in ? dn : in;
  for (int64_t i = 0; i < n; ++i) dst[i] = src[idx[i]];
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ty_join_is_a_flat_lattice() {
        assert_eq!(Ty::Bot.join(Ty::I64), Ty::I64);
        assert_eq!(Ty::I64.join(Ty::Bot), Ty::I64);
        // An integer stays one (`3 / 2` is 1), so the two never share a C variable.
        assert_eq!(Ty::I64.join(Ty::F64), Ty::Top);
        assert_eq!(Ty::F64.join(Ty::I64), Ty::Top);
        assert_eq!(Ty::I64.join(Ty::I64), Ty::I64);
        assert_eq!(Ty::Str.join(Ty::I64), Ty::Top);
        assert_eq!(Ty::ArrI64.join(Ty::ArrF64), Ty::Top);
        assert_eq!(Ty::Top.join(Ty::Bot), Ty::Top);
    }

    #[test]
    fn ctag_maps_to_value_classes() {
        assert_eq!(Ty::from_tag(CTag::I64), Some(Ty::I64));
        assert_eq!(Ty::from_tag(CTag::ArrF64), Some(Ty::ArrF64));
        assert_eq!(Ty::from_tag(CTag::Dyn), None);
        assert_eq!(Ty::arr_of(Ty::F64), Some(Ty::ArrF64));
        assert_eq!(Ty::ArrStr.elem(), Some(Ty::Str));
    }

    #[test]
    fn affine_forms_add_scale_and_cancel() {
        let i = Lin::var(7);
        let two_i_plus_3 = i.scale(2).add(&Lin::constant(3), 1);
        assert_eq!(two_i_plus_3.terms, vec![(7, 2)]);
        assert_eq!(two_i_plus_3.off, 3);
        let zero = i.add(&i, -1);
        assert!(zero.terms.is_empty(), "i - i cancels");
        let two_vars = i.add(&Lin::var(9), 1);
        assert_eq!(two_vars.terms.len(), 2);
    }

    #[test]
    fn constant_folding_follows_vm_semantics() {
        assert!(
            fold(BinK::Div, Cst::I(7), Cst::I(0)).is_none(),
            "stops the program"
        );
        assert!(fold(BinK::Rem, Cst::I(7), Cst::I(0)).is_none());
        assert!(matches!(fold(BinK::Add, Cst::I(1), Cst::F(0.5)), Some(Cst::F(f)) if f == 1.5));
        assert!(matches!(
            fold(BinK::Lt, Cst::I(1), Cst::I(2)),
            Some(Cst::B(true))
        ));
        assert!(matches!(
            fold(BinK::Add, Cst::I(i64::MAX), Cst::I(1)),
            Some(Cst::I(i64::MIN))
        ));
    }

    #[test]
    fn c_literals_are_well_formed() {
        assert_eq!(lit_i(5), "5LL");
        assert_eq!(lit_i(-5), "(-5LL)");
        assert_eq!(lit_i(i64::MIN), "(-9223372036854775807LL-1)");
        assert_eq!(lit_f(1.0), "1.0");
        assert_eq!(lit_f(-2.5), "(-2.5)");
        assert_eq!(lit_f(f64::INFINITY), "INFINITY");
        assert_eq!(sanitize("a.b-c"), "a__2eb__2dc");
        assert_eq!(sanitize(""), "anon");
    }

    #[test]
    fn state_join_drops_disagreeing_classes_and_constants() {
        let mut a = State::new(2);
        let mut b = State::new(2);
        a.locals = vec![Ty::I64, Ty::I64];
        b.locals = vec![Ty::F64, Ty::I64];
        a.lcst = vec![Some(Cst::I(1)), Some(Cst::I(4))];
        b.lcst = vec![Some(Cst::F(1.0)), Some(Cst::I(4))];
        let j = a.join(&b, |_| true, true).unwrap();
        assert_eq!(j.locals, vec![Ty::Dyn, Ty::I64]);
        let unread = a.join(&b, |_| false, true).unwrap();
        assert_eq!(unread.locals, vec![Ty::Top, Ty::I64]);
        assert!(j.lcst[0].is_none());
        assert!(matches!(j.lcst[1], Some(Cst::I(4))));
        let mut c = State::new(2);
        c.stack.push(Ty::I64);
        assert!(
            a.join(&c, |_| true, true).is_err(),
            "stack depth mismatch must be rejected"
        );
    }

    #[test]
    fn state_join_keeps_agreeing_string_keys_only() {
        let mut a = State::new(0);
        let mut b = State::new(0);
        a.stack = vec![Ty::Str, Ty::Str, Ty::I64];
        b.stack = vec![Ty::Str, Ty::Str, Ty::I64];
        a.skey = vec![Some(3), Some(4), None];
        b.skey = vec![Some(3), Some(5), None];
        let j = a.join(&b, |_| true, true).unwrap();
        assert_eq!(j.skey, vec![Some(3), None, None]);
        assert!(a.same(&a.clone()));
        assert!(!a.same(&b), "differing string keys are different states");
    }

    #[test]
    fn exposed_reads_distinguishes_private_temporaries_from_carried_values() {
        // body: r1 = r0 (r0 read first => exposed); r2 = 1; use r2 (not exposed).
        let ops = vec![
            Op::LoadLocal(0),
            Op::StoreLocal(1),
            Op::LoadConst(0),
            Op::StoreLocal(2),
            Op::LoadLocal(2),
            Op::Pop,
        ];
        let chunk = Chunk {
            ops,
            ..Chunk::default()
        };
        let ex = exposed_reads(&chunk, 0, 6, 4);
        assert!(ex.contains(&0));
        assert!(!ex.contains(&2), "defined before use within the iteration");
        assert!(!ex.contains(&1));
    }

    #[test]
    fn slot_liveness_stops_at_redefinition() {
        let ops = vec![Op::StoreLocal(3), Op::LoadLocal(3), Op::Return];
        let chunk = Chunk {
            ops,
            ..Chunk::default()
        };
        assert!(
            !slot_live_after(&chunk, 0, 3, 3, 4),
            "redefined before read"
        );
        assert!(slot_live_after(&chunk, 1, 3, 3, 4), "read directly");
    }

    fn fields(spec: &[(&str, Ty)]) -> Vec<(String, Ty)> {
        spec.iter().map(|(n, t)| (n.to_string(), *t)).collect()
    }

    #[test]
    fn struct_class_joins_only_with_itself() {
        assert_eq!(Ty::Struct(3).join(Ty::Struct(3)), Ty::Struct(3));
        assert_eq!(Ty::Struct(3).join(Ty::Bot), Ty::Struct(3));
        assert_eq!(Ty::Struct(3).join(Ty::Struct(4)), Ty::Top);
        assert_eq!(Ty::Struct(3).join(Ty::F64), Ty::Top);
        assert_eq!(Ty::Struct(3).join(Ty::Unit), Ty::Top);
        assert!(Ty::Struct(0).has_repr());
        assert!(Ty::Struct(0).is_field());
        assert!(!Ty::Struct(0).is_scalar() && !Ty::Struct(0).is_arr());
        assert!(!Ty::Unit.is_field() && !Ty::Top.is_field() && !Ty::Bot.is_field());
        assert!(
            Ty::ArrEmpty.is_field(),
            "`[]` defaults are legal struct fields"
        );
    }

    #[test]
    fn struct_arrays_are_growable_typed_arrays() {
        let a = Ty::ArrStruct(2);
        assert!(a.is_arr() && a.is_iter_arr() && !a.is_flat_arr());
        assert!(a.is_field() && a.has_repr());
        assert_eq!(a.elem(), Some(Ty::Struct(2)));
        assert_eq!(Ty::arr_of(Ty::Struct(2)), Some(a));
        assert_eq!(Ty::grow_of(Ty::Struct(2)), Some(a));
        assert_eq!(a.cty(), "sup_s2_t *");
        assert_eq!(a.c_elem(), "sup_s2_t");
        assert_eq!(a.zero(), "nullptr");
        assert_eq!(
            names("l1", a),
            ("l1_aS2".to_string(), "l1_aS2_n".to_string())
        );
        // `[]` widens into the struct array; distinct element structs never mix.
        assert_eq!(Ty::ArrEmpty.join(a), a);
        assert_eq!(a.join(Ty::ArrEmpty), a);
        assert_eq!(a.join(a), a);
        assert_eq!(a.join(Ty::ArrStruct(3)), Ty::Top);
        assert_eq!(a.join(Ty::ArrI64), Ty::Top);
        assert_eq!(a.join(Ty::Struct(2)), Ty::Top);
    }

    #[test]
    fn empty_array_field_widens_to_struct_array_on_first_push() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let body = p
            .intern_struct(Some("Body".into()), &fields(&[("x", Ty::F64)]))
            .unwrap();
        let world = p
            .intern_struct(
                Some("World".into()),
                &fields(&[("bodies", Ty::ArrEmpty), ("g", Ty::F64)]),
            )
            .unwrap();
        assert!(!p.holds_arr(Ty::Struct(world)), "`[]` owns no storage yet");
        assert!(p.boxable(world), "an empty field boxes as an empty array");
        p.changed = false;
        // Re-registering with `[]` again is a no-op.
        p.intern_struct(
            Some("World".into()),
            &fields(&[("bodies", Ty::ArrEmpty), ("g", Ty::F64)]),
        )
        .unwrap();
        assert!(!p.changed);
        // First push (`w.bodies = arr_push(w.bodies, b)`) fixes the element class.
        assert_eq!(
            p.widen_field(world, "bodies", Ty::ArrStruct(body)),
            Ok(true)
        );
        assert!(p.changed);
        let f = p.structs[world as usize].field("bodies").unwrap().ty;
        assert_eq!(f, Ty::ArrStruct(body));
        // Later `[]` literals fit the widened field.
        assert_eq!(p.widen_field(world, "bodies", Ty::ArrEmpty), Ok(false));
        assert!(p.holds_arr(Ty::Struct(world)));
        assert!(p.boxable(world));
        // With a list of another class, the field holds general values.
        assert_eq!(p.widen_field(world, "bodies", Ty::ArrI64), Ok(true));
        let f = p.structs[world as usize].field("bodies").unwrap().ty;
        assert_eq!(f, Ty::Dyn);
        // Scalar `[]` fields widen to the scalar arrays as before.
        let q = p
            .intern_struct(Some("Q".into()), &fields(&[("xs", Ty::ArrEmpty)]))
            .unwrap();
        assert_eq!(p.widen_field(q, "xs", Ty::ArrI64), Ok(true));
        assert_eq!(p.structs[q as usize].field("xs").unwrap().ty, Ty::ArrI64);
    }

    #[test]
    fn empty_array_field_reserves_its_length_member() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        assert!(
            p.intern_struct(None, &fields(&[("a", Ty::ArrEmpty), ("a__n", Ty::I64)]))
                .is_err()
        );
    }

    #[test]
    fn struct_array_sizes_feed_the_stack_budget() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let v = p
            .intern_struct(
                None,
                &fields(&[("x", Ty::F64), ("y", Ty::F64), ("z", Ty::F64)]),
            )
            .unwrap();
        assert_eq!(p.size_of(Ty::Struct(v)), 24);
        assert_eq!(p.elem_bytes(Ty::ArrStruct(v)), 24);
        assert_eq!(p.elem_bytes(Ty::ArrI64), 8);
        assert_eq!(p.elem_bytes(Ty::ArrAI), 16);
    }

    #[test]
    fn self_referential_struct_arrays_are_not_boxable() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let node = p
            .intern_struct(
                Some("Node".into()),
                &fields(&[("kids", Ty::ArrEmpty), ("v", Ty::I64)]),
            )
            .unwrap();
        p.widen_field(node, "kids", Ty::ArrStruct(node)).unwrap();
        assert!(
            !p.boxable(node),
            "no finite boxing order for a recursive struct"
        );
        assert_eq!(struct_order(&p, Ty::struct_id), vec![node]);
    }

    #[test]
    fn struct_array_typedefs_forward_declare_and_box_late_element_structs() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        // `World2D.{bodies: []}` registers before `Body` exists.
        let world = p
            .intern_struct(
                Some("World2D".into()),
                &fields(&[("bodies", Ty::ArrEmpty), ("gy", Ty::F64)]),
            )
            .unwrap();
        let empty = p
            .intern_struct(Some("E".into()), &fields(&[("xs", Ty::ArrEmpty)]))
            .unwrap();
        let body = p
            .intern_struct(
                Some("Body".into()),
                &fields(&[("x", Ty::F64), ("y", Ty::F64)]),
            )
            .unwrap();
        p.widen_field(world, "bodies", Ty::ArrStruct(body)).unwrap();
        let t = struct_typedefs(&p);
        let fwd = t.find("typedef struct sup_s2_t sup_s2_t;").unwrap();
        let def = t.find("typedef struct sup_s0_t { /* World2D */").unwrap();
        assert!(fwd < def, "element struct forward-declared first:\n{t}");
        for member in [
            "  sup_s2_t *bodies;",
            "  int64_t bodies__n;",
            "  double gy;",
        ] {
            assert!(t.contains(member), "missing `{member}` in\n{t}");
        }
        let e = &t[t.find("typedef struct sup_s1_t {").unwrap()..];
        let e = &e[..e.find("} sup_s1_t;").unwrap()];
        assert!(e.contains("char sup_empty_;") && !e.contains("xs"), "{e}");
        assert_eq!(empty, 1);
        let h = struct_helpers(&p);
        let box_body = h.find("static inline SuperVal sup_box_s2(").unwrap();
        let box_world = h.find("static inline SuperVal sup_box_s0(").unwrap();
        assert!(
            box_body < box_world,
            "element helpers precede their users:\n{h}"
        );
        assert!(
            h.contains("sup_box_as2(const sup_s2_t *p, int64_t n)"),
            "{h}"
        );
        assert!(h.contains("sup_box_as2(v.bodies, v.bodies__n)"), "{h}");
        assert!(
            h.contains("super_obj_put(o, SUP_LIT(\"xs\"), super_arr(super_arr_alloc(0)));"),
            "{h}"
        );
    }

    #[test]
    fn struct_class_c_spelling() {
        assert_eq!(Ty::Struct(7).cty(), "sup_s7_t ");
        assert_eq!(Ty::Struct(7).zero(), "{}");
        assert_eq!(Ty::Struct(7).zero_expr(), "(sup_s7_t){}");
        assert_eq!(
            names("l2", Ty::Struct(7)),
            ("l2_S7".to_string(), String::new())
        );
        assert_eq!(c_member("x"), "x");
        assert_eq!(c_member("default"), "default_");
        assert_eq!(c_member("int"), "int_");
        assert_eq!(c_member("_Float64"), "_Float64_");
        assert_eq!(len_member("cells"), "cells__n");
    }

    #[test]
    fn struct_registry_interns_by_label_and_field_set() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let a = p
            .intern_struct(Some("P".into()), &fields(&[("x", Ty::F64), ("y", Ty::F64)]))
            .unwrap();
        assert!(p.changed);
        p.changed = false;
        // Same label + field set in another order is the same class.
        let b = p
            .intern_struct(Some("P".into()), &fields(&[("y", Ty::F64), ("x", Ty::F64)]))
            .unwrap();
        assert_eq!(a, b);
        assert!(!p.changed, "re-registering an identical shape is a no-op");
        // Field order is the first site's (C layout / boxed key order).
        let order: Vec<&str> = p.structs[a as usize]
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(order, ["x", "y"]);
        // A different label or field set is a different class.
        let q = p
            .intern_struct(Some("Q".into()), &fields(&[("x", Ty::F64), ("y", Ty::F64)]))
            .unwrap();
        let anon = p
            .intern_struct(None, &fields(&[("x", Ty::F64), ("y", Ty::F64)]))
            .unwrap();
        let wider = p
            .intern_struct(Some("P".into()), &fields(&[("x", Ty::F64)]))
            .unwrap();
        assert_eq!(
            BTreeSet::from([a, q, anon, wider]).len(),
            4,
            "distinct shapes must not alias"
        );
    }

    #[test]
    fn struct_fields_of_several_classes_are_general() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let id = p
            .intern_struct(Some("R".into()), &fields(&[("w", Ty::I64), ("s", Ty::Str)]))
            .unwrap();
        p.changed = false;
        assert_eq!(p.widen_field(id, "w", Ty::I64), Ok(false));
        assert!(!p.changed);
        for (name, other) in [("w", Ty::F64), ("s", Ty::I64)] {
            assert_eq!(p.widen_field(id, name, other), Ok(true));
            let now = p.structs[id as usize].field(name).unwrap().ty;
            assert_eq!(now, Ty::Dyn);
            assert_eq!(p.widen_field(id, name, other), Ok(false));
        }
        // Unknown fields are errors (boxed fallback).
        assert!(p.widen_field(id, "nope", Ty::I64).is_err());
        let u = p
            .intern_struct(None, &fields(&[("u", Ty::Unit)]))
            .expect("`none` may become a value later");
        assert_eq!(p.structs[u as usize].field("u").unwrap().ty, Ty::Unit);
        assert_eq!(p.widen_field(u, "u", Ty::I64), Ok(true));
        let now = p.structs[u as usize].field("u").unwrap().ty;
        assert!(matches!(now, Ty::Opt(_)), "{now:?}");
        let e = p
            .intern_struct(None, &fields(&[("e", Ty::ArrEmpty)]))
            .expect("`[]` default fields are legal");
        assert_eq!(p.structs[e as usize].field("e").unwrap().ty, Ty::ArrEmpty);
        assert_eq!(p.widen_field(e, "e", Ty::ArrF64), Ok(true));
        assert_eq!(p.structs[e as usize].field("e").unwrap().ty, Ty::ArrF64);
    }

    #[test]
    fn struct_members_never_collide() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        // `a` (array) owns `a__n`, so a field spelled `a__n` must be rejected.
        assert!(
            p.intern_struct(None, &fields(&[("a", Ty::ArrI64), ("a__n", Ty::I64)]))
                .is_err()
        );
        // `int` is `int_` in C, and `int_` is `int__`.
        assert!(
            p.intern_struct(None, &fields(&[("int", Ty::I64), ("int_", Ty::I64)]))
                .is_ok()
        );
        // A scalar named like a length member is fine without the matching array.
        assert!(
            p.intern_struct(None, &fields(&[("a", Ty::I64), ("a__n", Ty::I64)]))
                .is_ok()
        );
    }

    #[test]
    fn optional_return_join_keeps_the_value_class() {
        assert_eq!(ret_join(Ty::Unit, Ty::I64, true), (Ty::I64, true));
        assert_eq!(ret_join(Ty::ArrStr, Ty::Unit, true), (Ty::ArrStr, true));
        assert_eq!(
            ret_join(Ty::Struct(3), Ty::Unit, true),
            (Ty::Struct(3), true)
        );
        // Module code keeps the plain lattice.
        assert_eq!(ret_join(Ty::Unit, Ty::I64, false), (Ty::Top, false));
        assert_eq!(ret_join(Ty::Unit, Ty::Range, true), (Ty::Dyn, false));
        assert_eq!(ret_join(Ty::Unit, Ty::Unit, true), (Ty::Unit, false));
        assert_eq!(ret_join(Ty::Bot, Ty::F64, true), (Ty::F64, false));
        // Results that have nothing in common are general values.
        assert_eq!(ret_join(Ty::I64, Ty::F64, true), (Ty::Dyn, false));
    }

    #[test]
    fn absent_return_yields_a_placeholder_per_class() {
        assert_eq!(absent_return(Ty::I64), "return 0;");
        assert_eq!(absent_return(Ty::F64), "return 0.0;");
        assert_eq!(absent_return(Ty::Bool), "return false;");
        assert_eq!(absent_return(Ty::Str), "return SUP_LIT(\"\");");
        assert_eq!(absent_return(Ty::Dyn), "return SUPER_NULL;");
        assert_eq!(absent_return(Ty::Struct(2)), "return (sup_s2_t){};");
        for t in [Ty::ArrI64, Ty::ArrBool, Ty::ArrStruct(1)] {
            assert_eq!(absent_return(t), "{ *ret_len = 0; return nullptr; }");
        }
        assert_eq!(absent_return(Ty::Unit), "return;");
    }

    #[test]
    fn bool_arrays_are_dense_flat_arrays() {
        assert_eq!(Ty::arr_of(Ty::Bool), Some(Ty::ArrBool));
        assert_eq!(Ty::grow_of(Ty::Bool), Some(Ty::ArrBool));
        assert_eq!(Ty::ArrBool.elem(), Some(Ty::Bool));
        assert!(Ty::ArrBool.is_arr() && Ty::ArrBool.is_flat_arr() && Ty::ArrBool.is_iter_arr());
        assert!(Ty::ArrBool.has_boxed_form());
        assert_eq!(Ty::ArrBool.cty(), "bool *");
        assert_eq!(Ty::ArrBool.c_elem(), "bool");
        assert_eq!(Ty::ArrEmpty.join(Ty::ArrBool), Ty::ArrBool);
        assert_eq!(Ty::ArrBool.join(Ty::ArrI64), Ty::Top);
        assert_eq!(Ty::Dyn.join(Ty::ArrBool), Ty::Dyn);
    }

    #[test]
    fn a_boxed_value_makes_the_merge_boxed() {
        for t in [
            Ty::I64,
            Ty::F64,
            Ty::Bool,
            Ty::Str,
            Ty::ArrF64,
            Ty::Struct(0),
            Ty::ArrStruct(0),
        ] {
            assert_eq!(Ty::Dyn.join(t), Ty::Dyn);
            assert_eq!(t.join(Ty::Dyn), Ty::Dyn);
        }
        assert_eq!(Ty::Dyn.join(Ty::Dyn), Ty::Dyn);
        assert_eq!(Ty::Dyn.join(Ty::Range), Ty::Dyn);
        assert_eq!(Ty::Dyn.join(Ty::ArrAI), Ty::Dyn);
        assert_eq!(Ty::Dyn.join(Ty::Unit), Ty::Dyn);
    }

    #[test]
    fn unresolved_instances_fail_leaves_and_bottom_cycles_first() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let ids: Vec<usize> = (0..6).map(|k| p.add_inst(None, vec![Ty::I64; k])).collect();
        // 0 → 1 → 2 (leaf); 3 ↔ 4 (cycle); 0 → 3; 5 resolved; 1 → 5.
        for (from, to) in [(0, 1), (1, 2), (3, 4), (4, 3), (0, 3), (1, 5)] {
            p.insts[ids[from]].callees.insert(ids[to]);
        }
        for k in 0..5 {
            p.insts[ids[k]].saw_bot = true;
        }
        let mut doomed = unresolved_bottom(&p);
        doomed.sort();
        assert_eq!(
            doomed,
            [2, 3, 4],
            "callers wait for their unresolved callees"
        );
        for k in doomed {
            p.insts[k].failed = Some("x".into());
        }
        // Next sweep: 1 is now a leaf among the open instances; 0 still waits on it.
        assert_eq!(unresolved_bottom(&p), [1]);
        p.insts[1].failed = Some("x".into());
        assert_eq!(unresolved_bottom(&p), [0]);
        p.insts[0].failed = Some("x".into());
        assert!(unresolved_bottom(&p).is_empty());
    }

    #[test]
    fn struct_array_and_boxing_capabilities() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let flat = p
            .intern_struct(
                Some("V".into()),
                &fields(&[("x", Ty::F64), ("tag", Ty::Str)]),
            )
            .unwrap();
        let grid = p
            .intern_struct(Some("G".into()), &fields(&[("cells", Ty::ArrI64)]))
            .unwrap();
        let names = p
            .intern_struct(Some("N".into()), &fields(&[("ss", Ty::ArrStr)]))
            .unwrap();
        let outer = p
            .intern_struct(
                Some("O".into()),
                &fields(&[("v", Ty::Struct(flat)), ("g", Ty::Struct(grid))]),
            )
            .unwrap();
        assert!(!p.holds_arr(Ty::Struct(flat)));
        assert!(p.holds_arr(Ty::Struct(grid)));
        assert!(
            p.holds_arr(Ty::Struct(outer)),
            "nested array storage escapes too"
        );
        assert!(p.holds_arr(Ty::ArrF64) && !p.holds_arr(Ty::F64));
        assert!(p.boxable(flat));
        assert!(p.boxable(grid));
        assert!(p.boxable(names), "string arrays bridge by copy");
        assert!(p.boxable(outer));
        let flags = p
            .intern_struct(Some("F".into()), &fields(&[("bs", Ty::ArrBool)]))
            .unwrap();
        assert!(p.boxable(flags));
        let rows = p
            .intern_struct(Some("R".into()), &fields(&[("gs", Ty::ArrStruct(grid))]))
            .unwrap();
        assert!(p.boxable(rows), "struct arrays bridge element-wise");
        let pending = p
            .intern_struct(
                Some("P".into()),
                &fields(&[("o", Ty::Struct(outer)), ("later", Ty::ArrEmpty)]),
            )
            .unwrap();
        assert!(p.boxable(pending));
    }

    #[test]
    fn struct_typedefs_and_helpers_are_emitted_in_dependency_order() {
        let chunk = Chunk::default();
        let interner = Interner::new();
        let analysis = Analysis::new(&chunk, &interner);
        let mut p = Plan::new(&chunk, &interner, &analysis, HashSet::new());
        let v = p
            .intern_struct(
                Some("Vec2".into()),
                &fields(&[("x", Ty::F64), ("y", Ty::F64)]),
            )
            .unwrap();
        p.intern_struct(
            Some("Body".into()),
            &fields(&[
                ("pos", Ty::Struct(v)),
                ("hits", Ty::I64),
                ("default", Ty::Bool),
                ("trail", Ty::ArrF64),
            ]),
        )
        .unwrap();
        let t = struct_typedefs(&p);
        let vec2 = t.find("typedef struct sup_s0_t { /* Vec2 */").unwrap();
        let body = t.find("typedef struct sup_s1_t { /* Body */").unwrap();
        assert!(vec2 < body, "nested struct defined first:\n{t}");
        for member in [
            "  sup_s0_t pos;",
            "  int64_t hits;",
            "  bool default_;",
            "  double *trail;",
            "  int64_t trail__n;",
            "} sup_s1_t;",
        ] {
            assert!(t.contains(member), "missing `{member}` in\n{t}");
        }
        let h = struct_helpers(&p);
        for owner in [
            "sup_hold_s1(sup_s1_t v)",
            "sup_drop_s1(sup_s1_t v)",
            "v.trail = (double *)sup_dup(v.trail, v.trail__n, sizeof(double), NULL);",
        ] {
            assert!(h.contains(owner), "missing `{owner}` in\n{h}");
        }
        assert!(
            !h.contains("sup_hold_s0"),
            "plain numbers hold nothing:\n{h}"
        );
        assert!(
            h.contains("static inline SuperVal sup_box_s1(sup_s1_t v) {"),
            "{h}"
        );
        assert!(h.contains("super_obj_alloc(4, 0, \"Body\")"), "{h}");
        assert!(
            h.contains("super_obj_put(o, SUP_LIT(\"pos\"), sup_box_s0(v.pos));"),
            "{h}"
        );
        assert!(
            h.contains("super_obj_put(o, SUP_LIT(\"default\"), super_bool(v.default_));"),
            "{h}"
        );
        assert!(h.contains("sup_box_af(v.trail, v.trail__n)"), "{h}");
        assert!(
            struct_typedefs(&Plan::new(&chunk, &interner, &analysis, HashSet::new())).is_empty()
        );
    }

    #[test]
    fn unused_labels_are_stripped_but_goto_targets_kept() {
        let body = "  L_3:;\n    x = 1;\n    goto L_12;\n  L_1:;\n  L_12:;\n    if (c) goto L_120;\n  L_120:;\n";
        let out = strip_unused_labels(body);
        assert_eq!(
            out,
            "    x = 1;\n    goto L_12;\n  L_12:;\n    if (c) goto L_120;\n  L_120:;\n"
        );
        assert_eq!(strip_unused_labels(""), "");
    }

    #[test]
    fn names_encode_class_suffixes() {
        assert_eq!(names("l3", Ty::I64), ("l3_i".to_string(), String::new()));
        assert_eq!(
            names("l3", Ty::ArrF64),
            ("l3_af".to_string(), "l3_af_n".to_string())
        );
        assert_eq!(
            names("it", Ty::Range),
            ("it_rlo".to_string(), "it_rhi".to_string())
        );
    }
}
