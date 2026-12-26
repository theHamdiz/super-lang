//! Calls of functions that name a generic type, `first[T](of: Stack[T]) : T`, without the types.

use super::fit::Fit;
use super::*;
use crate::generics::Generics;

/// One of the functions that a call may mean, and what its parameters would stand for.
struct Candidate {
    name: SymId,
    types: Option<Vec<TypeExpr>>,
    /// All arguments that are known fit.
    fits: bool,
    /// So many parameters say more than `T`.
    says: usize,
}

impl SemanticAnalyzer<'_> {
    /// `first(stack)`: find out what `T` is. The call is checked in the next round, when there is
    /// a `first` for it. `None` if `expr` is no such call.
    pub(super) fn check_open_call(
        &mut self,
        expr: &Expr,
        expected: Option<TypeId>,
    ) -> Option<TypeId> {
        if self.generics.open.is_empty() {
            return None;
        }
        let key = span_key(expr.span());
        let name = *self.generics.open.get(&key)?;
        if self.no_open_calls.contains(&key) {
            return None;
        }
        let mut receiver = None;
        let args = match expr {
            Expr::Call { callee, args, .. } => {
                if matches!(callee.as_ref(), Expr::Ident(name, _) if self.find_local(*name).is_some())
                {
                    return None;
                }
                args
            }
            Expr::Pipeline {
                base, method, args, ..
            } => {
                let ty = self.check_expr(base, None);
                // A method of the receiver, or a module in front of the name.
                let owner = self.owner_of(ty);
                if owner.is_some_and(|owner| self.method_family(owner, *method).is_some())
                    || self.promised_method(ty, *method).is_some()
                {
                    self.no_open_calls.insert(key);
                    return None;
                }
                if !matches!(self.kind(ty), TypeKind::Module { .. }) {
                    receiver = Some(base.as_ref());
                }
                args
            }
            _ => return None,
        };
        let given: Vec<&Expr> = receiver.into_iter().chain(args).collect();
        let family = self.generics.families.get(&name)?.clone();
        let of_functions = self.interner.intern("Fn");
        // `|x| => x + 1` gets the type of `x` from the other arguments, and so does `it + 1`
        // where a function is wanted.
        let known: Vec<Option<TypeId>> = given
            .iter()
            .enumerate()
            .map(|(at, arg)| {
                let mut patterns = family.iter().filter_map(|own| self.generics.function(*own));
                let takes_one = patterns.any(|f| {
                    let ty = f.params.get(at).map(|p| &p.ty);
                    matches!(ty, Some(TypeExpr::Apply { name, args, .. }) if *name == of_functions && args.len() == 2)
                });
                let waits = calls::needs_context(arg) || takes_one && self.is_step(arg);
                (!waits).then(|| self.check_expr(arg, None))
            })
            .collect();
        if self.has_exact(name, &known) {
            self.no_open_calls.insert(key);
            return None;
        }
        let several = family.len() > 1;
        let mut best: Option<Candidate> = None;
        for own in family {
            let Some(found) = self.try_pattern(own, expr.span(), &given, &known, expected) else {
                continue;
            };
            let rank = |c: &Candidate| (c.fits && c.types.is_some(), c.fits, c.says);
            if best.as_ref().is_none_or(|b| rank(&found) > rank(b)) {
                best = Some(found);
            }
        }
        let best = best.filter(|c| !several || c.fits);
        // Another function of this name, whose types are no question.
        if best.as_ref().is_none_or(|c| c.types.is_none()) && self.has_plain(name) {
            return None;
        }
        match best {
            Some(Candidate {
                name: own,
                types: Some(types),
                ..
            }) => {
                let known = known.iter().flatten().all(|ty| !self.has_unknown_part(*ty));
                let told = match known {
                    true => &mut self.typed.told,
                    false => &mut self.typed.told_late,
                };
                told.insert((key, name), (own, types));
            }
            _ => {
                let (message, help) = self.generics.bare(name, self.interner);
                let at = match expr {
                    Expr::Call { callee, .. } => callee.span(),
                    _ => expr.span(),
                };
                self.report_type(at, err::E0203, message, help);
            }
        }
        Some(self.builtin("_"))
    }

    fn has_plain(&self, name: SymId) -> bool {
        let own = self.canonical(name);
        [name, own]
            .iter()
            .any(|name| self.typed.families.contains_key(name))
    }

    /// Is there a function without type parameters that takes just these arguments?
    fn has_exact(&self, name: SymId, args: &[Option<TypeId>]) -> bool {
        let own = self.canonical(name);
        let families = [name, own];
        let mut family = families
            .iter()
            .filter_map(|name| self.typed.families.get(name))
            .flatten();
        family.any(|f| {
            f.generics.is_empty()
                && f.params.len() == args.len()
                && f.params.iter().zip(args).all(|((_, ty, ..), arg)| {
                    arg.is_none_or(|arg| {
                        !self.has_unknown_part(arg) && self.fit(arg, *ty) == Fit::Yes
                    }) && self.is_known(*ty)
                })
        })
    }

    /// Is there a part of `ty` that is not known?
    fn has_unknown_part(&self, ty: TypeId) -> bool {
        match self.kind(ty) {
            TypeKind::Chan(t) => self.has_unknown_part(*t),
            TypeKind::Func { params, ret } => {
                let mut parts = params.iter().chain([ret]);
                parts.any(|t| self.has_unknown_part(*t))
            }
            _ => self.has_unknown(ty),
        }
    }

    /// What the parameters of the pattern `own` stand for in a call. `None` if it does not take
    /// so many arguments.
    fn try_pattern(
        &mut self,
        own: SymId,
        at: Span,
        given: &[&Expr],
        known: &[Option<TypeId>],
        expected: Option<TypeId>,
    ) -> Option<Candidate> {
        let function = self.generics.function(own)?;
        let params: Vec<SymId> = function.generics.iter().map(|p| p.name).collect();
        let takes: Vec<TypeExpr> = function.params.iter().map(|p| p.ty.clone()).collect();
        let ret = function.ret.clone();
        let several = self
            .generics
            .families
            .values()
            .any(|f| f.len() > 1 && f.contains(&own));
        if several && takes.len() != given.len() {
            return None;
        }
        let unknown = self.interner.intern("_");
        let mut search = Search {
            params: &params,
            unknown,
            function: self.interner.intern("Fn"),
            whole: ["i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64"]
                .map(|name| self.interner.intern(name)),
            floats: ["f32", "f64"].map(|name| self.interner.intern(name)),
            found: HashMap::new(),
        };
        for ((arg, param), ty) in given.iter().zip(&takes).zip(known) {
            if let Some(ty) = ty {
                let got = self.written(*ty, arg.span());
                search.compare(&self.generics, param, &got);
            }
        }
        if let (Some(ret), Some(expected)) = (&ret, expected) {
            let got = self.written(expected, at);
            search.compare(&self.generics, ret, &got);
        }
        for ((arg, param), ty) in given.iter().zip(&takes).zip(known) {
            if ty.is_none() && (matches!(arg, Expr::Lambda { .. }) || self.is_step(arg)) {
                let mut hint = param.clone();
                search.fill_in(&mut hint);
                let hint = self.resolve_type_expr(&hint);
                let ty = self.check_expr(arg, Some(hint));
                let got = self.written(ty, arg.span());
                search.compare(&self.generics, param, &got);
            }
        }
        let mut fits = true;
        for (param, ty) in takes.iter().zip(known) {
            if let (Some(ty), true) = (ty, several) {
                let mut want = param.clone();
                let of = match &want {
                    TypeExpr::Apply { name, .. } if *name != search.function => Some(*name),
                    _ => None,
                };
                fits &= match of {
                    Some(of) => match *self.kind(*ty) {
                        TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => {
                            self.generics.origin.get(&name) == Some(&of)
                        }
                        TypeKind::Infer => true,
                        _ => false,
                    },
                    None => {
                        search.fill_in(&mut want);
                        let want = self.resolve_type_expr(&want);
                        self.fit(*ty, want) == Fit::Yes
                    }
                };
            }
        }
        let bare = |ty: &&TypeExpr| matches!(ty, TypeExpr::Named(name, _) if params.contains(name));
        let says = takes.len() - takes.iter().filter(bare).count();
        let mut found = search.found;
        Some(Candidate {
            name: own,
            types: params.iter().map(|p| found.remove(p)).collect(),
            fits,
            says,
        })
    }

    /// `ty` as the source would write it, with `_` where it is not known.
    fn written(&mut self, ty: TypeId, at: Span) -> TypeExpr {
        let unknown = self.interner.intern("_");
        let kind = self.kind(ty).clone();
        let mut boxed = |ty| Box::new(self.written(ty, at));
        match kind {
            TypeKind::Optional(inner) => TypeExpr::Optional(boxed(inner), at),
            TypeKind::Error(inner) => TypeExpr::Error(boxed(inner), at),
            TypeKind::Array(inner) => TypeExpr::List(boxed(inner), at),
            TypeKind::Chan(inner) => TypeExpr::Chan(boxed(inner), at),
            TypeKind::Map { key, value } => TypeExpr::Map(boxed(key), boxed(value), at),
            TypeKind::Func { params, ret } => TypeExpr::Apply {
                module: None,
                name: self.interner.intern("Fn"),
                args: params
                    .into_iter()
                    .chain([ret])
                    .map(|ty| self.written(ty, at))
                    .collect(),
                span: at,
            },
            TypeKind::Struct { name, .. }
            | TypeKind::Sum { name, .. }
            | TypeKind::Named(name)
            | TypeKind::TraitBound { name }
                if !self.is_anonymous(name) =>
            {
                TypeExpr::Named(name, at)
            }
            TypeKind::Infer => {
                let name = self.typed.stand_ins.get(&ty).copied();
                TypeExpr::Named(name.unwrap_or(unknown), at)
            }
            // `{a: 1, b: 2}` can be a map.
            TypeKind::Struct { fields, .. } if !fields.is_empty() => {
                let mut joined = Some(fields[0].ty);
                for field in &fields[1..] {
                    joined = joined.and_then(|ty| self.join(ty, field.ty));
                }
                let value = joined.unwrap_or_else(|| self.builtin("_"));
                let key = TypeExpr::Named(self.interner.intern("str"), at);
                TypeExpr::Map(Box::new(key), Box::new(self.written(value, at)), at)
            }
            TypeKind::Struct { .. }
            | TypeKind::Task(_)
            | TypeKind::Shared(_)
            | TypeKind::Module { .. }
            | TypeKind::Never
            | TypeKind::Void
            | TypeKind::TypeMeta
            | TypeKind::Code(_) => TypeExpr::Named(unknown, at),
            _ => {
                let name = self.type_name(ty);
                TypeExpr::Named(self.interner.intern(&name), at)
            }
        }
    }
}

/// What the parameters of a function stand for in a call.
struct Search<'a> {
    params: &'a [SymId],
    unknown: SymId,
    /// The name `Fn`.
    function: SymId,
    whole: [SymId; 8],
    floats: [SymId; 2],
    found: HashMap<SymId, TypeExpr>,
}

impl Search<'_> {
    /// A value of type `got` goes to a place of type `want`.
    fn compare(&mut self, generics: &Generics, want: &TypeExpr, got: &TypeExpr) {
        use TypeExpr::*;
        match (want, got) {
            (Named(name, _), _) if self.params.contains(name) => {
                if self.has_gap(got) {
                    return;
                }
                let found = self.found.entry(*name).or_insert_with(|| got.clone());
                // `two(1, 2.5)`: a whole number becomes a float, not the other way round.
                if let (Named(first, _), Named(other, _)) = (&*found, got)
                    && self.whole.contains(first)
                    && self.floats.contains(other)
                {
                    *found = got.clone();
                }
            }
            (Optional(a, _) | Error(a, _), Optional(b, _) | Error(b, _))
            | (List(a, _), List(b, _))
            | (Chan(a, _), Chan(b, _)) => self.compare(generics, a, b),
            (Optional(a, _) | Error(a, _), _) => self.compare(generics, a, got),
            (Map(k, v, _), Map(has_k, has_v, _)) => {
                self.compare(generics, k, has_k);
                self.compare(generics, v, has_v);
            }
            (Apply { name, args, .. }, Named(own, _)) if generics.origin.get(own) == Some(name) => {
                for (want, got) in args
                    .iter()
                    .zip(generics.args.get(own).into_iter().flatten())
                {
                    self.compare(generics, want, got);
                }
            }
            (
                Apply { name, args, .. },
                Apply {
                    name: other,
                    args: has,
                    ..
                },
            ) if name == other && args.len() == has.len() => {
                for (want, got) in args.iter().zip(has) {
                    self.compare(generics, want, got);
                }
            }
            _ => {}
        }
    }

    /// Write what is known so far into the type of a parameter.
    fn fill_in(&self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, span) if self.params.contains(name) => {
                let found = self.found.get(name).cloned();
                *ty = found.unwrap_or(TypeExpr::Named(self.unknown, *span));
            }
            TypeExpr::Optional(ty, _)
            | TypeExpr::Error(ty, _)
            | TypeExpr::List(ty, _)
            | TypeExpr::Chan(ty, _) => self.fill_in(ty),
            TypeExpr::Map(key, value, _) => {
                self.fill_in(key);
                self.fill_in(value);
            }
            TypeExpr::Apply { name, args, .. } if *name == self.function => {
                for arg in args {
                    self.fill_in(arg);
                }
            }
            TypeExpr::Apply { span, .. } => *ty = TypeExpr::Named(self.unknown, *span),
            _ => {}
        }
    }

    /// Is a part of `ty` unknown?
    fn has_gap(&self, ty: &TypeExpr) -> bool {
        match ty {
            TypeExpr::Named(name, _) => *name == self.unknown,
            TypeExpr::Optional(ty, _)
            | TypeExpr::Error(ty, _)
            | TypeExpr::List(ty, _)
            | TypeExpr::Chan(ty, _) => self.has_gap(ty),
            TypeExpr::Map(key, value, _) => self.has_gap(key) || self.has_gap(value),
            TypeExpr::Apply { args, .. } => args.iter().any(|ty| self.has_gap(ty)),
            _ => true,
        }
    }
}
