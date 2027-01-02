//! `Month = i64 where 1 <= it && it <= 12`: which values reach a place of such a type.
//!
//! The type has an id of its own and the kind of its base. What is read from a place is of the
//! plain type, so only places have the condition, and every value on its way into one is
//! checked, unless it comes from another place of the same type.

use super::fit::Fit;
use super::*;
use crate::ast::Refinement;
use crate::refine::{Constant, constant};

/// A type with a condition.
#[derive(Clone, Debug)]
pub struct Refined {
    pub name: SymId,
    /// The plain type.
    pub base: TypeId,
    /// The type it is written with, which may have a condition too.
    of: TypeId,
    cond: Expr,
    written: SymId,
}

impl TypedModule {
    /// `i64 where 1 <= it && it <= 12` for a type with a condition, as the source has it.
    pub fn condition(&self, ty: TypeId, names: &Interner) -> Option<String> {
        let refined = self.refined.get(&ty)?;
        let of = self.type_name(refined.of, names);
        Some(format!("{of} where {}", names.resolve(refined.written)))
    }
}

impl SemanticAnalyzer<'_> {
    pub(super) fn define_refined(&mut self, module: &Module) {
        let mut todo: Vec<(SymId, &Refinement)> = Vec::new();
        for item in &module.items {
            if let Item::Struct(s) = item
                && let Some(refinement) = &s.refinement
            {
                todo.push((s.name, refinement));
                self.note_type_docs(s.name, s.docs);
            }
        }
        let mut waiting: HashSet<TypeId> = todo
            .iter()
            .filter_map(|(name, _)| self.typed.structs.get(name).copied())
            .collect();
        while !todo.is_empty() {
            let before = todo.len();
            todo.retain(|(name, refinement)| {
                let of = self.resolve_type_expr(&refinement.base);
                if waiting.contains(&of) {
                    return true;
                }
                let ty = self.typed.structs[name];
                waiting.remove(&ty);
                self.define_refined_type(ty, *name, of, refinement);
                false
            });
            if todo.len() == before {
                break;
            }
        }
        for (name, refinement) in todo {
            let label = self.interner.resolve(name).to_owned();
            self.report_type(
                refinement.base.span(),
                err::E0201,
                format!("`{label}` stands for itself"),
                "write the type of the values before `where`",
            );
            let any = TypeKind::Infer;
            *self.typed.types.get_type_mut(self.typed.structs[&name]) = any;
        }
    }

    fn define_refined_type(
        &mut self,
        ty: TypeId,
        name: SymId,
        of: TypeId,
        refinement: &Refinement,
    ) {
        let base = self.plain(of);
        let kind = self.kind(base).clone();
        *self.typed.types.get_type_mut(ty) = kind.clone();
        // A list or a struct changes piece by piece, and in between it may be anything.
        let whole = matches!(kind, TypeKind::Bool | TypeKind::Str | TypeKind::Duration);
        if !whole && !self.is_numeric(base) {
            if !matches!(self.kind(base), TypeKind::Never) {
                let shown = self.type_name(base);
                self.report_type(
                    refinement.base.span(),
                    err::E0201,
                    format!("a condition stands behind a number, `bool`, `str` or `duration`, not `{shown}`"),
                    "give the fields or elements a type with a condition",
                );
            }
            return;
        }
        let refined = Refined {
            name,
            base,
            of,
            cond: refinement.cond.clone(),
            written: refinement.written,
        };
        self.typed.refined.insert(ty, refined);
    }

    /// `ty` or what is in `ty?` and `ty!`, if that has a condition.
    fn condition_of(&self, ty: TypeId) -> Option<TypeId> {
        match *self.kind(ty) {
            TypeKind::Optional(t) | TypeKind::Error(t) => self.condition_of(t),
            _ => self.typed.refined.contains_key(&ty).then_some(ty),
        }
    }

    /// `ty` without a condition; `?` and `!` stay.
    pub(super) fn plain(&mut self, ty: TypeId) -> TypeId {
        if self.typed.refined.is_empty() {
            return ty;
        }
        if let Some(refined) = self.typed.refined.get(&ty) {
            return refined.base;
        }
        match *self.kind(ty) {
            TypeKind::Optional(t) if self.condition_of(t).is_some() => {
                let t = self.plain(t);
                self.typed.types.alloc_type(TypeKind::Optional(t))
            }
            TypeKind::Error(t) if self.condition_of(t).is_some() => {
                let t = self.plain(t);
                self.typed.types.alloc_type(TypeKind::Error(t))
            }
            _ => ty,
        }
    }

    /// The type of an expression that reads a place. What the place promises is kept aside.
    pub(super) fn read(&mut self, key: u64, ty: TypeId) -> TypeId {
        if let Some(condition) = self.condition_of(ty) {
            let before = self.exact.get(&key).copied();
            let same =
                before.is_none_or(|b| b.and_then(|b| self.condition_of(b)) == Some(condition));
            self.exact.insert(key, same.then_some(ty));
        }
        self.plain(ty)
    }

    /// The type of the place that `expr` names, with its condition.
    pub(super) fn place_type(&self, expr: &Expr) -> Option<TypeId> {
        let key = span_key(expr.span());
        let exact = self.exact.get(&key).copied().flatten();
        exact.or_else(|| self.typed.expr_types.get(&key).copied())
    }

    /// The element type of a literal whose elements were checked against `wanted` one by one.
    pub(super) fn wanted_condition(&self, wanted: Option<TypeId>) -> Option<TypeId> {
        wanted.filter(|ty| self.condition_of(*ty).is_some())
    }

    /// Is there a condition on a part of `ty`, where nothing can check it?
    pub(super) fn hides_condition(&self, ty: TypeId) -> bool {
        if self.typed.refined.is_empty() {
            return false;
        }
        match *self.kind(ty) {
            TypeKind::Optional(t) | TypeKind::Error(t) => self.hides_condition(t),
            TypeKind::Array(t)
            | TypeKind::Chan(t)
            | TypeKind::Shared(t)
            | TypeKind::Task(t)
            | TypeKind::Map { value: t, .. }
            | TypeKind::Func { ret: t, .. } => {
                self.condition_of(t).is_some() || self.hides_condition(t)
            }
            _ => false,
        }
    }

    /// Like `fit`, for the elements of a list and other parts, which are not checked one by one.
    pub(super) fn fit_part(&self, got: TypeId, want: TypeId) -> Fit {
        if self.keeps_condition(got, want) {
            self.fit(got, want)
        } else {
            Fit::No
        }
    }

    /// Is the condition of `want`, if it has one, known to hold for a `got`?
    pub(super) fn keeps_condition(&self, got: TypeId, want: TypeId) -> bool {
        match self.condition_of(want) {
            None => true,
            Some(condition) => {
                matches!(self.kind(got), TypeKind::Never | TypeKind::Void)
                    || matches!(*self.kind(got), TypeKind::Optional(t)
                        if matches!(self.kind(t), TypeKind::Never))
                    || self.condition_of(got) == Some(condition)
            }
        }
    }

    /// What tests the condition of `want` on a `got`. The functions of the type itself are that
    /// test.
    pub(super) fn condition_test(&self, got: TypeId, want: TypeId) -> Option<Test> {
        let refined = self.typed.refined.get(&self.condition_of(want)?)?;
        if self.method_of == Some(refined.name) {
            return None;
        }
        let mut given = got;
        while let TypeKind::Optional(t) | TypeKind::Error(t) = *self.kind(given) {
            given = t;
        }
        Some(Test::Refined {
            name: refined.name,
            known: self.is_known(given)
                && !matches!(
                    self.kind(given),
                    TypeKind::TraitBound { .. } | TypeKind::Sum { .. }
                )
                && self.is_float(given) == self.is_float(refined.base),
            absent: matches!(self.kind(want), TypeKind::Optional(_) | TypeKind::Error(_)),
        })
    }

    /// Decides the condition of `want` for a constant. Whether it holds for the value of `e` is
    /// noted for `note_held`; if it does not, that is an error.
    pub(super) fn decide_condition(&mut self, want: TypeId, e: &Expr) {
        let Some(condition) = self.condition_of(want) else {
            return;
        };
        let Some(mut value) = constant(e, None, self.interner) else {
            return;
        };
        let mut at = condition;
        let mut certain = true;
        while let Some(refined) = self.typed.refined.get(&at).cloned() {
            if let Constant::Int(n) = value
                && self.is_float(refined.base)
            {
                value = Constant::Float(n as f64);
            }
            match constant(&refined.cond, Some(&value), self.interner) {
                Some(Constant::Bool(true)) => {}
                Some(Constant::Bool(false)) => {
                    let name = self.interner.resolve(refined.name).to_owned();
                    let name = super_core::names::plain(&name).into_owned();
                    let written = self.interner.resolve(refined.written).to_owned();
                    self.report_type(
                        e.span(),
                        err::E0201,
                        format!("this is not a `{name}`"),
                        format!("a `{name}` is a value where `{written}`"),
                    );
                    return;
                }
                _ => certain = false,
            }
            at = refined.of;
        }
        if certain {
            self.exact.insert(span_key(e.span()), Some(condition));
        }
    }

    /// A declared function checks its own parameters, so nothing is left to do before the call.
    pub(super) fn settle_argument(&mut self, got: TypeId, want: TypeId, e: &Expr) {
        self.decide_condition(want, e);
        let want = self.plain(want);
        let _ = self.settle(got, want, e);
    }
}
