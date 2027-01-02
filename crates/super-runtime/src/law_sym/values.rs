//! Errors whose text depends on an input, lists and maps that reach a declared type, and `drop`
//! methods that nobody can observe.

use super::{AggKind, Array, Exec, Halt, State, Step, Storage, Sym, is_float, opaque, stuck};
use crate::bytecode::{Chunk, Op};
use crate::value::Value;
use std::collections::HashSet;
use std::rc::Rc;
use super_core::{Interner, Num};

const NO_FIT: &str = "a value may not be of the type that is declared for it";

impl Exec<'_, '_> {
    /// `value` in a place whose type is `shape`, as `shapes::fit` has it.
    pub(super) fn fitted(&mut self, s: &mut State, value: &Sym, shape: &str) -> Step<Sym> {
        if let Some(known) = self.lower(value) {
            return match crate::shapes::fit(known, shape) {
                Ok(v) => Ok(self.lift(v)),
                Err(_) => stuck(NO_FIT),
            };
        }
        let inner = shape.get(1..).unwrap_or_default();
        let same = Ok(value.clone());
        match (shape.as_bytes().first(), value) {
            (_, Sym::Dead) => Err(Halt::DeadRead),
            (Some(b'*' | b'=') | None, _) => same,
            (Some(b'?'), Sym::Failed(_)) => same,
            (Some(b'?'), _) => self.fitted(s, value, inner),
            (Some(b'i'), Sym::Int(_))
            | (Some(b'b'), Sym::Bool(_))
            | (Some(b's'), Sym::Text(_) | Sym::Written(_)) => same,
            (Some(sign), Sym::Int(n))
                if let Some(num) = Num::of_sign(char::from(*sign))
                    && num.bounds().is_some() =>
            {
                self.in_width(s, *n, num)?;
                same
            }
            (Some(b'f'), Sym::Int(_) | Sym::Float(_)) => {
                let f = self.to_float(value)?;
                Ok(self.float(f))
            }
            (Some(b'n'), Sym::Agg(a)) if a.kind.type_name() == Some(inner) => same,
            (Some(b'['), Sym::Array(a)) => {
                if inner.starts_with('*') || (a.storage == Storage::Ints && inner == "i") {
                    return same;
                }
                let items = a.items.iter().map(|item| self.fitted(s, item, inner));
                let items = items.collect::<Step<Vec<_>>>()?;
                let storage = match a.storage {
                    Storage::Ints if items.iter().any(is_float) => Storage::Any,
                    kept => kept,
                };
                Ok(self.settle(Sym::Array(Rc::new(Array { storage, items }))))
            }
            (Some(b'['), Sym::Bytes(bytes)) => match inner.bytes().next() {
                Some(b'*') => same,
                Some(b'i' | b'C' | b'h' | b'H' | b'w' | b'W') => {
                    let items = bytes.iter().map(|byte| Sym::Int(*byte)).collect();
                    let storage = Storage::Ints;
                    Ok(self.settle(Sym::Array(Rc::new(Array { storage, items }))))
                }
                _ => stuck(NO_FIT),
            },
            (Some(b'{'), Sym::Agg(a)) if a.kind.is_map() => {
                let mut a = a.as_ref().clone();
                for part in a.fields.values_mut() {
                    *part = self.fitted(s, part, inner)?;
                }
                Ok(self.settle(Sym::Agg(Rc::new(a))))
            }
            (_, Sym::Opaque(what)) => stuck(opaque(what)),
            _ => stuck(NO_FIT),
        }
    }

    /// `value` in a field of `holder`, for whose type `all` declares what fits.
    pub(super) fn fitted_in(
        &mut self,
        s: &mut State,
        value: &Sym,
        holder: &Sym,
        all: &str,
    ) -> Step<Sym> {
        let declared = match holder {
            Sym::Conc(holder) => crate::shapes::declared_in(holder, all),
            Sym::Agg(holder) => {
                let case = match &holder.kind {
                    AggKind::Sum { case, .. } => Some(case.variant()),
                    _ => None,
                };
                let owner = holder.kind.type_name();
                owner.map_or(Ok(None), |owner| crate::shapes::declared(owner, case, all))
            }
            Sym::Opaque(what) => return stuck(opaque(what)),
            Sym::Dead => return Err(Halt::DeadRead),
            _ => Ok(None),
        };
        match declared {
            Ok(Some((shape, _))) => self.fitted(s, value, shape),
            Ok(None) => Ok(value.clone()),
            Err(why) => stuck(why),
        }
    }

    /// An error with this message.
    pub(super) fn failed(&self, message: Sym) -> Sym {
        match message {
            Sym::Conc(v) => Sym::Conc(Value::Error(v.as_str().into())),
            again @ Sym::Failed(_) => again,
            text @ (Sym::Text(_) | Sym::Written(_) | Sym::Opaque(_)) => Sym::Failed(Rc::new(text)),
            _ => {
                let text = Sym::Opaque("the text of an error".into());
                Sym::Failed(Rc::new(text))
            }
        }
    }

    /// The message of an error.
    pub(super) fn message(s: &Sym) -> Option<Sym> {
        match s {
            Sym::Failed(text) => Some(text.as_ref().clone()),
            Sym::Conc(Value::Error(text)) => Some(Sym::Conc(Value::Str(text.as_str().into()))),
            _ => None,
        }
    }
}

/// Whether nothing outside of a value can tell if and when its `drop` method runs: it ends,
/// cannot stop the program, and only works on the value itself.
pub(super) fn unobserved(chunk: &Chunk, names: &Interner, function: u16) -> bool {
    let mut open = vec![function];
    let mut seen = HashSet::new();
    while let Some(function) = open.pop() {
        if !seen.insert(function) {
            // It may call itself.
            return false;
        }
        let Some(entry) = chunk.functions.get(usize::from(function)) else {
            return false;
        };
        let mut todo = vec![entry.entry as usize];
        let mut reached = HashSet::new();
        while let Some(at) = todo.pop() {
            if !reached.insert(at) {
                continue;
            }
            let Some(op) = chunk.ops.get(at) else {
                return false;
            };
            match op {
                Op::LoadConst(_)
                | Op::LoadLocal(_)
                | Op::StoreLocal(_)
                | Op::Release(_)
                | Op::BeginDrop
                | Op::Move(..)
                | Op::Add
                | Op::Sub
                | Op::Mul
                | Op::AddImm(_)
                | Op::SubImm(_)
                | Op::MulImm(_)
                | Op::ToFloat
                | Op::Not
                | Op::Eq
                | Op::Ne
                | Op::Lt
                | Op::Le
                | Op::Gt
                | Op::Ge
                | Op::And
                | Op::OrLog
                | Op::JumpIfFalse(_)
                | Op::JumpIfTrue(_)
                | Op::JumpIfLt(_)
                | Op::JumpIfGe(_)
                | Op::JumpIfEq(_)
                | Op::JumpIfNe(_)
                | Op::Return
                | Op::Pop
                | Op::Dup
                | Op::MakeArray(_)
                | Op::MakeMap(_)
                | Op::GetField(_)
                | Op::SetField(_)
                | Op::MakeRange
                | Op::IterBegin
                | Op::IterNext(_)
                | Op::IterPop
                | Op::LoopStep { .. }
                | Op::PushIt
                | Op::PushIndex
                | Op::Nop => {}
                // Only loops over a list or range go back, and they end.
                Op::Jump(to) => {
                    let to = *to as usize;
                    if to <= at && !matches!(chunk.ops.get(to), Some(Op::IterNext(_))) {
                        return false;
                    }
                }
                Op::Call(f, _) | Op::CallMut(f, ..) => open.push(*f),
                Op::CallHost(name, _) => {
                    let name = crate::traits::bare_name(names.resolve(*name));
                    if !matches!(
                        name,
                        "sys_str_len" | "sys_byte_len" | "sys_chr" | "sys_arr_len"
                    ) {
                        return false;
                    }
                }
                _ => return false,
            }
            todo.extend(op.jump_target().map(|to| to as usize));
            if !matches!(op, Op::Return | Op::Jump(_)) {
                todo.push(at + 1);
            }
        }
    }
    true
}
