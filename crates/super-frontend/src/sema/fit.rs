//! Which types fit where: the rules behind E0201 and E0202.
//!
//! `_` fits everywhere and everything fits it. Two known types either fit or are an error.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fit {
    Yes,
    /// The value may be `none` or an error, and would fit without that.
    Unhandled,
    No,
}

impl Fit {
    fn and(self, other: Fit) -> Fit {
        match (self, other) {
            (Fit::Yes, x) | (x, Fit::Yes) => x,
            (Fit::No, _) | (_, Fit::No) => Fit::No,
            _ => Fit::Unhandled,
        }
    }
}

impl SemanticAnalyzer<'_> {
    pub(super) fn kind(&self, ty: TypeId) -> &TypeKind {
        self.typed.types.get_type(ty)
    }

    pub(super) fn is_known(&self, ty: TypeId) -> bool {
        !matches!(self.kind(ty), TypeKind::Infer)
    }

    /// Does `ty` stand for the parameter of a generic function, in the function itself?
    pub(super) fn is_stand_in(&self, ty: TypeId) -> bool {
        self.typed.stand_ins.contains_key(&ty)
    }

    /// Does `ty` say something about the parameter of a generic function?
    pub(super) fn mentions_stand_in(&self, ty: TypeId) -> bool {
        match self.kind(ty) {
            TypeKind::Infer => self.is_stand_in(ty),
            TypeKind::Optional(t)
            | TypeKind::Error(t)
            | TypeKind::Array(t)
            | TypeKind::Chan(t)
            | TypeKind::Shared(t)
            | TypeKind::Task(t)
            | TypeKind::Map { value: t, .. } => self.mentions_stand_in(*t),
            TypeKind::Func { params, ret } => params
                .iter()
                .chain([ret])
                .any(|t| self.mentions_stand_in(*t)),
            _ => false,
        }
    }

    pub(super) fn is_int(&self, ty: TypeId) -> bool {
        self.is_numeric(ty) && !matches!(self.kind(ty), TypeKind::F32 | TypeKind::F64)
    }

    /// The number type, if it is one of less than 64 bits.
    pub(super) fn narrow(&self, ty: TypeId) -> Option<Num> {
        self.kind(ty).narrow()
    }

    /// The type that numbers of type `ty` are computed with, which is also what a variable
    /// has that starts as one: `u8` and the other whole numbers become `i64`, `f32` `f64`.
    pub(super) fn wide(&mut self, ty: TypeId) -> TypeId {
        match *self.kind(ty) {
            TypeKind::Optional(inner) if self.narrow(inner).is_some() => {
                let inner = self.wide(inner);
                self.wrap(TypeKind::Optional(inner))
            }
            _ => match self.narrow(ty) {
                Some(Num::F32) => self.builtin("f64"),
                Some(_) => self.builtin("i64"),
                None => ty,
            },
        }
    }

    /// Is every number of type `got` one of `want`, for two number types?
    pub(super) fn covers(&self, got: TypeId, want: TypeId) -> bool {
        match (self.narrow(got), self.narrow(want)) {
            (_, None) => true,
            (Some(a), Some(b)) if a == b => true,
            (Some(a), Some(b)) => match (a.bounds(), b.bounds()) {
                (Some((low, high)), Some(_)) => b.has(low) && b.has(high),
                _ => false,
            },
            (None, Some(_)) => false,
        }
    }

    /// The width of the numbers in a list, or in the lists in it.
    pub(super) fn stored_as(&self, ty: TypeId) -> Option<Num> {
        match *self.kind(ty) {
            TypeKind::Array(item) => self.narrow(item).or_else(|| self.stored_as(item)),
            _ => None,
        }
    }

    /// Is it known what a list of type `ty` holds?
    pub(super) fn says_width(&self, ty: TypeId) -> bool {
        match *self.kind(ty) {
            TypeKind::Array(item) => self.says_width(item),
            _ => self.is_known(ty),
        }
    }

    /// Has the sum a case without payload? Those stand for their position as an integer.
    pub(super) fn has_tag_value(&self, ty: TypeId) -> bool {
        matches!(self.kind(ty), TypeKind::Sum { variants, .. }
            if variants.iter().any(|v| v.fields.is_empty()))
    }

    pub(super) fn fit(&self, got: TypeId, want: TypeId) -> Fit {
        use TypeKind::*;
        if got == want {
            return Fit::Yes;
        }
        if !self.is_known(got) && !self.is_stand_in(got) && self.hides_condition(want) {
            return Fit::No;
        }
        let yes = |ok: bool| if ok { Fit::Yes } else { Fit::No };
        // Inside of `largest[T](…)` only a `T` is a `T`.
        if self.is_stand_in(want) {
            return match self.kind(got) {
                Infer => yes(!self.is_stand_in(got)),
                Never | Module { .. } | Code(_) => Fit::Yes,
                Optional(inner) | Error(inner) if self.fit(*inner, want) == Fit::Yes => {
                    Fit::Unhandled
                }
                _ => Fit::No,
            };
        }
        if self.is_stand_in(got) {
            return match self.kind(want) {
                Infer | Never | Void | TypeMeta | Module { .. } | Code(_) => Fit::Yes,
                Optional(inner) | Error(inner) => self.fit(got, *inner),
                TraitBound { name } => yes(self.conforms(got, *name)),
                _ => Fit::No,
            };
        }
        match (self.kind(got), self.kind(want)) {
            // `s: Shape` is a value of one of the types that declare `Shape`. Which one it is,
            // is tested where a certain one is expected.
            (TraitBound { name: a }, TraitBound { name: b }) => yes(a == b),
            (TraitBound { .. }, Optional(inner) | Error(inner)) => self.fit(got, *inner),
            (TraitBound { name }, _) if self.is_known(want) => yes(self.conforms(want, *name)),
            (Infer | Never | Module { .. } | TraitBound { .. } | Code(_), _)
            | (_, Infer | Never | Void | TypeMeta | Module { .. } | Code(_)) => Fit::Yes,
            (_, TraitBound { name }) => yes(self.conforms(got, *name)),
            (Optional(a), Optional(b)) | (Error(a), Error(b)) => self.fit(*a, *b),
            // A path without a value gives `none`.
            (Void, Optional(_)) => Fit::Yes,
            (_, Optional(inner) | Error(inner)) if self.fit(got, *inner) == Fit::Yes => Fit::Yes,
            (Optional(inner) | Error(inner), _) => match self.fit(*inner, want) {
                Fit::No => Fit::No,
                _ => Fit::Unhandled,
            },
            (_, Optional(_) | Error(_)) => Fit::No,
            (Task(a), Task(b)) => self.fit_part(*a, *b),
            // What one side stores, the other one reads.
            (Shared(a), Shared(b)) | (Chan(a), Chan(b)) => match self.keeps_condition(*b, *a) {
                true => self.fit_part(*a, *b),
                false => Fit::No,
            },
            (Array(a), Array(b)) => self.fit_part(*a, *b),
            (Map { value: a, .. }, Map { value: b, .. }) => self.fit_part(*a, *b),
            (Func { params: a, ret: ra }, Func { params: b, ret: rb }) => {
                if a.len() != b.len() {
                    return Fit::No;
                }
                // A handler receives what the caller passes, so parameters fit the other way.
                a.iter()
                    .zip(b)
                    .fold(self.fit_part(*ra, *rb), |fit, (a, b)| {
                        fit.and(self.fit(*b, *a))
                    })
            }
            (Struct { name, fields, .. }, Map { value, .. }) if self.is_anonymous(*name) => fields
                .iter()
                .fold(Fit::Yes, |fit, f| fit.and(self.fit_part(f.ty, *value))),
            (Map { .. }, Struct { name, .. }) => yes(self.is_anonymous(*name)),
            (
                Struct {
                    name: a, fields, ..
                },
                Struct {
                    name: b,
                    fields: wanted,
                    ..
                },
            ) if self.is_anonymous(*a) && self.is_anonymous(*b) => self.fit_record(fields, wanted),
            (Struct { name: a, .. }, Struct { name: b, .. })
            | (Sum { name: a, .. }, Sum { name: b, .. }) => yes(a == b),
            (Bool, Bool) | (Str, Str) | (Duration, Duration) => Fit::Yes,
            (Sum { .. }, _) if self.is_int(want) => yes(self.has_tag_value(got)),
            _ if self.is_numeric(got) && self.is_numeric(want) => {
                yes(self.is_int(got) || !self.is_int(want))
            }
            _ => Fit::No,
        }
    }

    /// A record written `{a: 1}` has a type without a name.
    pub(super) fn is_anonymous(&self, name: SymId) -> bool {
        self.interner.resolve(name).is_empty()
    }

    /// Records fit by their fields; `got` may have more than `want` names.
    fn fit_record(&self, got: &[FieldLayout], want: &[FieldLayout]) -> Fit {
        want.iter().fold(Fit::Yes, |fit, field| {
            match got.iter().find(|f| f.name == field.name) {
                Some(f) => fit.and(self.fit_part(f.ty, field.ty)),
                None => Fit::No,
            }
        })
    }

    /// Does `ty` satisfy the trait? Builtin types have only the language's own traits.
    pub(super) fn conforms(&self, ty: TypeId, name: SymId) -> bool {
        self.conforms_with(ty, name, &[])
    }

    /// Does it satisfy the trait with these types, as in `T: Into[str]`?
    pub(super) fn conforms_with(&self, ty: TypeId, name: SymId, given: &[TypeExpr]) -> bool {
        let is_it = |own: &SymId| self.generics.is_trait(*own, name, given, self.interner);
        if let Some(bounds) = self.bounds.get(&ty) {
            return bounds.iter().any(is_it);
        }
        match self.kind(ty) {
            TypeKind::Infer | TypeKind::Never | TypeKind::TraitBound { .. } => true,
            TypeKind::Struct { .. } | TypeKind::Sum { .. } | TypeKind::Named(_) => {
                let owner = self.type_name_of(ty);
                let traits = owner.and_then(|owner| self.typed.impls.get(&owner));
                traits.is_some_and(|traits| traits.iter().any(is_it))
            }
            _ => super_core::traits::core_trait(self.interner.resolve(name)).is_some(),
        }
    }

    /// The type of a value that is an `a` on one path and a `b` on another; `None` if no type
    /// but `_` covers both.
    pub(super) fn join(&mut self, a: TypeId, b: TypeId) -> Option<TypeId> {
        use TypeKind::*;
        let (a, b) = match a == b {
            true => (a, b),
            false => (self.plain(a), self.plain(b)),
        };
        match (self.kind(a).clone(), self.kind(b).clone()) {
            (Never, _) => Some(b),
            (_, Never) => Some(a),
            _ if a == b => Some(a),
            (Infer, Infer) if self.is_stand_in(a) != self.is_stand_in(b) => Some(self.builtin("_")),
            (Infer, Void) if self.is_stand_in(a) => Some(self.wrap(Optional(a))),
            (Void, Infer) if self.is_stand_in(b) => Some(self.wrap(Optional(b))),
            (Infer, Optional(y)) if self.is_stand_in(a) => {
                self.join(a, y).map(|t| self.wrap(Optional(t)))
            }
            (Infer, Error(y)) if self.is_stand_in(a) => {
                self.join(a, y).map(|t| self.wrap(Error(t)))
            }
            (Optional(x), Infer) if self.is_stand_in(b) => {
                self.join(x, b).map(|t| self.wrap(Optional(t)))
            }
            (Error(x), Infer) if self.is_stand_in(b) => {
                self.join(x, b).map(|t| self.wrap(Error(t)))
            }
            _ if self.is_stand_in(a) || self.is_stand_in(b) => {
                let (known, other) = (self.kind(a), self.kind(b));
                let unknown = matches!((known, other), (Infer, Infer))
                    && !(self.is_stand_in(a) && self.is_stand_in(b));
                let plain = |ty| matches!(self.kind(ty), Infer) && !self.is_stand_in(ty);
                (unknown || plain(a) || plain(b)).then(|| self.builtin("_"))
            }
            (Infer, _) => Some(a),
            (_, Infer) => Some(b),
            (Void, Void) => Some(a),
            // A path without a value gives `none`.
            (Void, Optional(_)) => Some(b),
            (Optional(_), Void) => Some(a),
            (Void, _) => Some(self.typed.types.alloc_type(Optional(b))),
            (_, Void) => Some(self.typed.types.alloc_type(Optional(a))),
            (Optional(x), Optional(y)) => self.join(x, y).map(|t| self.wrap(Optional(t))),
            (Error(x), Error(y)) => self.join(x, y).map(|t| self.wrap(Error(t))),
            (Optional(_), Error(_)) | (Error(_), Optional(_)) => None,
            (Optional(x), _) => self.join(x, b).map(|t| self.wrap(Optional(t))),
            (_, Optional(y)) => self.join(a, y).map(|t| self.wrap(Optional(t))),
            (Error(x), _) => self.join(x, b).map(|t| self.wrap(Error(t))),
            (_, Error(y)) => self.join(a, y).map(|t| self.wrap(Error(t))),
            (Array(x), Array(y)) => {
                let same_storage = self.is_float(x) == self.is_float(y);
                let item = self.join(x, y).filter(|_| same_storage);
                let item = item.unwrap_or_else(|| self.builtin("_"));
                Some(self.wrap(Array(item)))
            }
            (Map { key, value: x }, Map { value: y, .. }) => {
                let same_storage = self.is_float(x) == self.is_float(y);
                let value = self.join(x, y).filter(|_| same_storage);
                let value = value.unwrap_or_else(|| self.builtin("_"));
                Some(self.wrap(Map { key, value }))
            }
            _ if self.is_numeric(a) && self.is_numeric(b) => {
                let ty = if self.is_int(a) { b } else { a };
                Some(self.wide(ty))
            }
            (TraitBound { .. }, _) => (self.fit(b, a) == Fit::Yes).then_some(a),
            (_, TraitBound { .. }) => (self.fit(a, b) == Fit::Yes).then_some(b),
            _ => (self.fit(a, b) == Fit::Yes && self.fit(b, a) == Fit::Yes).then_some(a),
        }
    }

    fn wrap(&mut self, kind: TypeKind) -> TypeId {
        self.typed.types.alloc_type(kind)
    }

    /// `got` reaches a place that holds `want`. Reports a mismatch once and goes on with `_`.
    pub(super) fn expect(&mut self, got: TypeId, want: TypeId, span: Span) -> TypeId {
        match self.fit(got, want) {
            Fit::Yes => return got,
            Fit::Unhandled => self.report_unhandled(got, want, span),
            Fit::No => self.report_mismatch(got, want, span),
        }
        self.builtin("_")
    }

    /// [`Self::expect`] for the value of `e`, which is converted if it is an integer and `want`
    /// a float. Returns the type it has afterwards.
    pub(super) fn settle(&mut self, got: TypeId, want: TypeId, e: &Expr) -> TypeId {
        self.decide_condition(want, e);
        if let Some(ty) = self.settle_number(want, e) {
            return ty;
        }
        self.note_held(span_key(e.span()), got, want);
        let ty = self.convert(got, want, e);
        self.plain(ty)
    }

    /// A whole number that is written down for a place of fewer bits fits there or is an error;
    /// the program has nothing to test. `None` if `e` or `want` is something else.
    fn settle_number(&mut self, want: TypeId, e: &Expr) -> Option<TypeId> {
        let inner = match *self.kind(want) {
            TypeKind::Optional(t) | TypeKind::Error(t) => t,
            _ => want,
        };
        let num = self.narrow(inner)?;
        let (low, high) = num.bounds()?;
        let n = written_number(e)?;
        if !num.has(n) {
            self.report_type(
                e.span(),
                err::E0201,
                format!("expected `{}`, found `{n}`", num.name()),
                format!(
                    "a `{}` holds {low} to {high}; declare a wider type",
                    num.name()
                ),
            );
        }
        Some(want)
    }

    /// A value of unknown type is tested when it reaches a place with a declared type.
    pub(super) fn note_held(&mut self, key: u64, got: TypeId, want: TypeId) {
        // From one place of the type to another.
        let known = self.exact.get(&key).copied().flatten();
        let want = match known.is_some_and(|ty| self.keeps_condition(ty, want)) {
            true => self.plain(want),
            false => want,
        };
        if self.mentions_stand_in(want) && !self.shape_known(got, want) {
            // What `T` is cannot be told here, so whoever calls this tests what it gives.
            self.trusting.insert(self.body_of);
        }
        if let Some(test) = self.test_of(got, want) {
            note(&mut self.typed.held, key, test);
        }
    }

    /// What has to be tested for a value known as `got` to be a `want`.
    pub(super) fn test_of(&mut self, got: TypeId, want: TypeId) -> Option<Test> {
        if let Some(test) = self.condition_test(got, want) {
            return Some(test);
        }
        let (inner, absent) = match *self.kind(want) {
            TypeKind::Optional(t) | TypeKind::Error(t) => (t, true),
            _ => (want, false),
        };
        if matches!(self.kind(inner), TypeKind::Array(_) | TypeKind::Map { .. }) {
            if self.shape_known(got, want) {
                return None;
            }
            let shape = self.shape_text(want);
            let name = self.type_name(want);
            return Some(Test::Shape {
                shape: self.interner.intern(&shape),
                name: self.interner.intern(&name),
            });
        }
        let mut given = got;
        while let TypeKind::Optional(t) | TypeKind::Error(t) = *self.kind(given) {
            given = t;
        }
        let open = matches!(
            self.kind(given),
            TypeKind::Infer | TypeKind::TraitBound { .. }
        );
        // `Color.Green` stands for an integer, and becomes one.
        let number = matches!(self.kind(given), TypeKind::Sum { .. }) && self.is_int(inner);
        let larger = self.is_numeric(given) && !self.covers(given, inner);
        if !open && !number && !larger {
            return None;
        }
        let held = match self.kind(inner) {
            TypeKind::Bool => Held::Bool,
            TypeKind::Str => Held::Str,
            TypeKind::Struct { name, .. } if !self.is_anonymous(*name) => Held::Named(*name),
            TypeKind::Sum { name, .. } => Held::Named(*name),
            _ if let Some(num) = self.narrow(inner) => Held::Num(num),
            _ if self.is_float(inner) => Held::Float,
            _ if self.is_int(inner) => Held::Int,
            _ => return None,
        };
        Some(Test::Held(held, absent))
    }

    /// Is a `got`, but not known to be a `want`, because of a function in it? What a function
    /// gives shows only when it is called, so that cannot be tested.
    pub(super) fn has_untested_function(&self, got: TypeId, want: TypeId) -> bool {
        use TypeKind::*;
        if self.hides_condition(want) && !self.shape_known(got, want) {
            return true;
        }
        match (self.kind(got), self.kind(want)) {
            (Func { ret: a, .. }, Func { ret: b, .. }) => !self.shape_known(*a, *b),
            (
                Optional(a) | Error(a) | Array(a) | Map { value: a, .. },
                Optional(b) | Error(b) | Array(b) | Map { value: b, .. },
            ) => self.has_untested_function(*a, *b),
            (Infer, Func { .. }) => true,
            _ => false,
        }
    }

    /// Does the checker know that a `got` is a `want`, also in all of its elements?
    pub(super) fn shape_known(&self, got: TypeId, want: TypeId) -> bool {
        use TypeKind::*;
        if got == want {
            return true;
        }
        if !self.keeps_condition(got, want) {
            return false;
        }
        if self.is_stand_in(want) {
            return matches!(self.kind(got), Never);
        }
        match (self.kind(got), self.kind(want)) {
            (Never | Void, _) | (_, Infer) => true,
            (Infer, _) => false,
            (TraitBound { name: a }, TraitBound { name: b }) => a == b,
            (Optional(a) | Error(a), Optional(b) | Error(b)) => self.shape_known(*a, *b),
            (_, Optional(b) | Error(b)) => self.shape_known(got, *b),
            (TraitBound { .. } | Optional(_) | Error(_), _) => false,
            (Sum { .. }, _) if self.is_int(want) => false,
            // Lists of different widths are stored in different ways.
            (Array(a), Array(b)) if self.is_numeric(*a) && self.is_numeric(*b) => {
                self.narrow(*a) == self.narrow(*b) && self.shape_known(*a, *b)
            }
            (Array(a), Array(b)) | (Map { value: a, .. }, Map { value: b, .. }) => {
                self.shape_known(*a, *b)
            }
            (Struct { fields, .. }, Map { value, .. }) => {
                fields.iter().all(|f| self.shape_known(f.ty, *value))
            }
            _ if self.is_numeric(got) && self.is_numeric(want) => {
                (self.is_float(got) || !self.is_float(want)) && self.covers(got, want)
            }
            _ => self.is_float(got) || !self.is_float(want),
        }
    }

    /// `[i64]` as `[i`: what `super_runtime::shapes` reads.
    fn shape_text(&self, ty: TypeId) -> String {
        self.typed.shape_text(ty, self.interner)
    }

    /// `@bytes` goes to a parameter without a type, which may store any number there: a copy
    /// with room for that is made for the call, and tested and copied back after it.
    pub(super) fn warn_converted(&mut self, param: SymId, place: TypeId, span: Span) {
        let (param, list) = (
            self.interner.resolve(param).to_owned(),
            self.type_name(place),
        );
        self.diagnostics.warn_code_help(
            DiagnosticKind::Type,
            span,
            err::E0308,
            format!("this `{list}` is converted before and after the call"),
            format!("`{param}` has no type, so it may take any number: declare `@{param}: {list}`"),
        );
    }

    /// Notes for every function what an argument of unknown type has to be.
    pub(super) fn note_taken(&mut self) {
        let any = self.builtin("_");
        let families: Vec<_> = self.typed.families.values().flatten().cloned().collect();
        for info in families {
            let tests = info
                .params
                .iter()
                .map(|(_, want, _)| self.test_of(any, *want));
            let tests = tests.collect();
            let names = info.params.iter().map(|(name, ..)| *name).collect();
            self.typed.taken.insert((span_key(info.span), names), tests);
        }
    }

    /// `@place` goes to a parameter that says less than the place about what may be stored:
    /// what comes back is tested. `local` is the variable, if the place is one.
    pub(super) fn note_handed_back(
        &mut self,
        arg: &Expr,
        place: TypeId,
        param: TypeId,
        local: Option<Span>,
    ) {
        if self.shape_known(param, place) {
            return;
        }
        if let Some(local) = local
            && self.loosen(local, place)
        {
            return;
        }
        if let Some(test) = self.test_of(param, place) {
            note(&mut self.typed.handed_back, span_key(arg.span()), test);
        }
    }

    /// Something that the checker knows too little about reaches the variable `local`, whose
    /// type nobody has written down. If that is a list, a map or a record, it is taken to hold
    /// anything from the start: to test each of its parts takes longer for a long one, and
    /// nobody asked for it. A list of numbers is tested at once.
    pub(super) fn loosen(&mut self, local: Span, ty: TypeId) -> bool {
        let numbers = matches!(*self.kind(ty), TypeKind::Array(item) if self.is_numeric(item));
        if numbers || !self.inferred_lists.contains(&local) {
            return false;
        }
        self.loose.insert(local);
        true
    }

    /// The type of the variable at `span`, which starts as a `ty` and declares no type.
    pub(super) fn inferred(&mut self, span: Span, ty: TypeId) -> TypeId {
        let may_loosen = match self.kind(ty) {
            TypeKind::Array(_) | TypeKind::Map { .. } => true,
            TypeKind::Struct { name, .. } => self.is_anonymous(*name),
            _ => false,
        };
        if may_loosen {
            self.inferred_lists.insert(span);
        }
        let ty = self.wide(ty);
        match self.loose.contains(&span) {
            true => self.loosened(ty),
            false => ty,
        }
    }

    /// The type of a variable that starts as a `ty` and may hold other things later.
    pub(super) fn loosened(&mut self, ty: TypeId) -> TypeId {
        let any = self.builtin("_");
        match *self.kind(ty) {
            TypeKind::Array(_) => self.wrap(TypeKind::Array(any)),
            TypeKind::Map { key, .. } => self.wrap(TypeKind::Map { key, value: any }),
            TypeKind::Struct { name, .. } if self.is_anonymous(name) => {
                let key = self.builtin("str");
                self.wrap(TypeKind::Map { key, value: any })
            }
            _ => ty,
        }
    }

    /// Is there a part of `ty` that nothing is known about?
    pub(super) fn has_unknown(&self, ty: TypeId) -> bool {
        match self.kind(ty) {
            TypeKind::Infer => !self.is_stand_in(ty),
            TypeKind::Optional(t)
            | TypeKind::Error(t)
            | TypeKind::Array(t)
            | TypeKind::Map { value: t, .. } => self.has_unknown(*t),
            _ => false,
        }
    }

    pub(super) fn convert(&mut self, got: TypeId, want: TypeId, e: &Expr) -> TypeId {
        let ty = self.expect(got, want, e.span());
        if ty != got {
            return ty;
        }
        self.note_to_float(span_key(e.span()), got, want);
        let converted = self.is_int(got) && self.is_float(want);
        if converted || !self.shape_known(got, want) {
            want
        } else {
            got
        }
    }

    fn report_unhandled(&mut self, got: TypeId, want: TypeId, span: Span) {
        let (got_name, want_name) = (self.type_name(got), self.type_name(want));
        let (what, block) = match self.kind(got) {
            TypeKind::Error(_) => ("fallible value", "or err { … }"),
            _ => ("optional value", "or { … }"),
        };
        self.report_type(
            span,
            err::E0202,
            format!("expected `{want_name}`, found `{got_name}` ({what})"),
            format!("unwrap with `or <default>` or `{block}` before using the `{want_name}` value"),
        );
    }

    pub(super) fn report_mismatch(&mut self, got: TypeId, want: TypeId, span: Span) {
        let (got_name, want_name) = (self.type_name(got), self.type_name(want));
        if let Some(route) = self.routes.get(&want) {
            let message = format!("{route} must return `{want_name}`, found `{got_name}`");
            let help =
                "return `http.ok(...)`, `http.json(...)`, or another `http.Response` constructor";
            self.report_type(span, err::E0201, message, help);
            return;
        }
        let message = if self.is_void(got) {
            format!("expected `{want_name}`, but this gives no value")
        } else {
            format!("expected `{want_name}`, found `{got_name}`")
        };
        let help = self.conversion_help(got, want);
        self.report_type(span, err::E0201, message, help);
    }

    /// `@x` where the function may store something in `x` that does not belong there.
    pub(super) fn report_not_lent(&mut self, place: TypeId, param: TypeId, span: Span) {
        let (place, param) = (self.type_name(place), self.type_name(param));
        self.report_type(
            span,
            err::E0201,
            format!("a `{place}` cannot be changed as a `{param}`"),
            format!("declare it as `{param}`, or pass a copy that is one"),
        );
    }

    fn conversion_help(&self, got: TypeId, want: TypeId) -> String {
        use TypeKind::*;
        let want_name = self.type_name(want);
        match (self.kind(got), self.kind(want)) {
            (F32 | F64, _) if self.is_int(want) => {
                "write `.to_int()` to drop the fraction, or declare the place `f64`".into()
            }
            (Str, _) if self.is_numeric(want) => {
                "text is not converted by itself; parse it, as in `parse_int(text) or 0`".into()
            }
            (Bool, _) if self.is_numeric(want) => {
                "write `value ? 1 : 0` to count a condition".into()
            }
            (Optional(_), Bool) => "write a comparison, as in `value != none`".into(),
            (_, Bool) if self.is_numeric(got) => "write a comparison, as in `value != 0`".into(),
            (Struct { name, .. }, Struct { .. }) if self.is_anonymous(*name) => {
                format!("write `.{{…}}` or `{want_name}{{…}}` to make a `{want_name}`")
            }
            (Bool, Str) | (_, Str) if self.is_numeric(got) || matches!(self.kind(got), Bool) => {
                "write `\"{value}\"` to make text of it".into()
            }
            (Void, _) => {
                format!(
                    "give a `{want_name}` on every path, or leave with `return`, `fail` or `panic`"
                )
            }
            _ => format!("give a `{want_name}` value, or change the declared type"),
        }
    }

    /// One error per place: a second finding about the same expression is a consequence.
    pub(super) fn report_type(
        &mut self,
        span: Span,
        code: &'static str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) {
        if self.reported.insert(span) {
            self.diagnostics
                .error_code_help(DiagnosticKind::Type, span, code, message, help);
        }
    }
}

/// `5` and `-5`.
pub(super) fn written_number(e: &Expr) -> Option<i64> {
    match e {
        Expr::Int(n, _) => Some(*n),
        Expr::Unary {
            op: UnOp::Neg,
            expr,
            ..
        } => written_number(expr)?.checked_neg(),
        _ => None,
    }
}

/// Several copies of one expression may need different tests; then there is none.
pub(super) fn note(tests: &mut HashMap<u64, Option<Test>>, key: u64, test: Test) {
    let seen = tests.entry(key).or_insert(Some(test));
    if *seen == Some(test) {
        return;
    }
    *seen = match (*seen, test) {
        // The test of a condition covers that of the plain type if it expects any value.
        (Some(Test::Refined { name, absent, .. }), _) | (_, Test::Refined { name, absent, .. }) => {
            Some(Test::Refined {
                name,
                known: false,
                absent,
            })
        }
        _ => None,
    };
}
