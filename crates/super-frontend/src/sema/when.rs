//! Arms of `when` and `select`.
//!
//! Each check adds the type of every arm to `types` and says whether some arm always matches.

use super::fit::Fit;
use super::*;

/// How an arm's value is used, as in [`SemanticAnalyzer::check_branch`].
type Use = Option<Option<TypeId>>;

impl SemanticAnalyzer<'_> {
    fn check_arm(&mut self, body: &Expr, want: Use, types: &mut Vec<(TypeId, Span)>) {
        let ty = self.check_branch_expr(body, want);
        types.push((ty, body.span()));
    }

    pub(super) fn check_single_when(
        &mut self,
        subject: Option<&Expr>,
        arms: &[WhenArm],
        span: Span,
        want: Use,
        types: &mut Vec<(TypeId, Span)>,
    ) -> bool {
        let subject_ty = subject.map(|s| self.check_expr(s, None));
        let variants = subject_ty.and_then(|ty| match self.kind(ty) {
            TypeKind::Sum { variants, .. } => Some(variants.clone()),
            _ => None,
        });
        let mut covered: HashSet<SymId> = HashSet::new();
        let mut sums: HashSet<SymId> = HashSet::new();
        let mut has_else = false;
        // Inside the arms, `it` is the subject.
        self.push_scope();
        if let (Some(subject), Some(ty)) = (subject, subject_ty) {
            let it = self.interner.intern("it");
            self.bind(it, ty, false, subject.span());
        }
        for arm in arms {
            match &arm.pattern {
                WhenPattern::Expr(e) => {
                    let Some(ty) = subject_ty else {
                        // `x = ch.recv() => …`: the message is `x`, and `it`.
                        self.check_select_arm(e, &arm.body, want, types);
                        continue;
                    };
                    if self.type_pattern(e).is_some() {
                        self.check_type_pattern(e);
                    } else {
                        self.check_pattern(e, ty);
                    }
                    if let Expr::NamedVariant {
                        sum, variant, args, ..
                    } = e
                        && args.is_empty()
                    {
                        covered.insert(*variant);
                        sums.insert(*sum);
                    }
                    self.check_arm(&arm.body, want, types);
                }
                WhenPattern::After(delay) => {
                    // `after 5.ms`, or a computed number of milliseconds.
                    let (duration, ms) = (self.builtin("duration"), self.builtin("i64"));
                    let ty = self.check_expr(delay, None);
                    if self.fit(ty, ms) != Fit::Yes {
                        self.expect(ty, duration, delay.span());
                    }
                    self.check_arm(&arm.body, want, types);
                }
                WhenPattern::Else => {
                    has_else = true;
                    self.check_arm(&arm.body, want, types);
                }
                WhenPattern::Tuple { span: at, .. } => {
                    self.report_type(
                        *at,
                        err::E0201,
                        "tuple when-arm requires `when (e1, e2, …)` with matching arity",
                        "write `when (a, b) { (P1, P2) => … }`",
                    );
                    self.check_arm(&arm.body, want, types);
                }
                WhenPattern::VariantBind {
                    sum,
                    variant,
                    fields,
                    span: at,
                    ..
                } => {
                    covered.insert(*variant);
                    sums.insert(*sum);
                    self.push_scope();
                    self.bind_payload(subject_ty, *sum, *variant, fields, *at);
                    self.check_arm(&arm.body, want, types);
                    self.pop_scope();
                }
            }
        }
        self.pop_scope();
        if has_else || subject.is_none() {
            // `select` waits until one of its arms can run.
            return true;
        }
        let Some(variants) = variants.filter(|v| !v.is_empty()) else {
            // An element of an array, say, is `_`. Arms for every case of one sum say what it is
            // meant to be; the value is dynamic, and tested where it goes.
            let all = subject_ty.is_some_and(|ty| !self.is_known(ty))
                && sums.len() == 1
                && sums.iter().all(|sum| self.has_only_cases(*sum, &covered));
            if all {
                types.push((self.builtin("_"), span));
            }
            return all;
        };
        let missing: Vec<_> = variants
            .iter()
            .filter(|v| !covered.contains(&v.name))
            .map(|v| format!("`{}`", self.interner.resolve(v.name)))
            .collect();
        if !missing.is_empty() {
            self.report_type(
                span,
                err::E0202,
                format!(
                    "non-exhaustive `when` on sum type; missing {}",
                    missing.join(", ")
                ),
                "cover every variant, or add an `else => …` arm",
            );
        }
        true
    }

    fn has_only_cases(&self, sum: SymId, cases: &HashSet<SymId>) -> bool {
        let kind = self.typed.sums.get(&sum).map(|ty| self.kind(*ty));
        matches!(kind, Some(TypeKind::Sum { variants, .. })
            if variants.iter().all(|v| cases.contains(&v.name)))
    }

    /// `Circle => …`: the type or trait that `pattern` names, and whether it is a trait.
    pub(super) fn type_pattern(&self, pattern: &Expr) -> Option<(SymId, bool)> {
        let Expr::Ident(name, _) = pattern else {
            return None;
        };
        if self.find_local(*name).is_some() {
            return None;
        }
        let is_type = |name: &SymId| {
            self.typed.structs.contains_key(name) || self.typed.sums.contains_key(name)
        };
        match self.typed.traits.contains_key(name) {
            true => Some((*name, true)),
            false => is_type(name).then_some((*name, false)),
        }
    }

    /// Has the type `own` the trait `name`?
    fn has_trait(&self, own: SymId, name: SymId) -> bool {
        let ty = (self.typed.structs.get(&own)).or(self.typed.sums.get(&own));
        ty.is_some_and(|ty| self.conforms(*ty, name))
    }

    /// Note which types [`Self::type_pattern`] means.
    fn check_type_pattern(&mut self, pattern: &Expr) {
        let Some((name, is_trait)) = self.type_pattern(pattern) else {
            return;
        };
        let at = pattern.span();
        let types = if is_trait {
            if super_core::traits::core_trait(self.interner.resolve(name)).is_some() {
                let shown = self.interner.resolve(name).to_owned();
                self.report_type(
                    at,
                    err::E0201,
                    format!("a value cannot be tested for `{shown}`"),
                    "name a type or a trait of the program, or write a condition",
                );
            }
            let has = |own: &&SymId| self.has_trait(**own, name);
            let mut types: Vec<SymId> = self.typed.impls.keys().filter(has).copied().collect();
            types.sort();
            types
        } else {
            vec![name]
        };
        self.typed.type_patterns.insert(span_key(at), types);
    }

    /// `pattern => …`: a condition, or a value to compare the subject with.
    fn check_pattern(&mut self, pattern: &Expr, subject: TypeId) {
        let of_subject = matches!(pattern, Expr::NamedVariant { .. });
        let ty = self.check_expr(pattern, of_subject.then_some(subject));
        // `it > 3` is a condition, but `ready` and `true` are values.
        let condition = matches!(self.kind(ty), TypeKind::Bool)
            && !matches!(pattern, Expr::Ident(..) | Expr::Bool(..));
        if condition || matches!(pattern, Expr::None(_)) {
            return;
        }
        if matches!(pattern, Expr::Range { .. }) && self.is_known(subject) {
            self.report_type(
                pattern.span(),
                err::E0201,
                format!("expected `{}`, found a range", self.type_name(subject)),
                "write the bounds as a condition: `it >= low && it < high => …`",
            );
        } else if self.fit(ty, subject) == Fit::No && self.fit(subject, ty) == Fit::No {
            self.report_mismatch(ty, subject, pattern.span());
        }
    }

    /// The names in `Status.Paid { amount } => …`.
    fn bind_payload(
        &mut self,
        subject: Option<TypeId>,
        sum: SymId,
        variant: SymId,
        fields: &[(SymId, SymId)],
        at: Span,
    ) {
        let sum = self.instance_of(sum, subject, at);
        // The pattern names its type, which also tells it for a subject of unknown type.
        let ty = subject
            .filter(|ty| self.is_known(*ty))
            .or_else(|| self.typed.sums.get(&sum).copied());
        let variants = ty.and_then(|ty| match self.kind(ty) {
            TypeKind::Sum { variants, .. } => Some(variants.clone()),
            _ => None,
        });
        let unknown = self.builtin("_");
        let layout = match &variants {
            Some(variants) => variants.iter().find(|v| v.name == variant),
            None => {
                self.report_type(
                    at,
                    err::E0202,
                    "payload destructuring requires a sum-typed `when` subject",
                    "match on a sum value, e.g. `when status { Status.Paid { amount } => … }`",
                );
                None
            }
        };
        if variants.is_some() && layout.is_none() {
            self.report_type(
                at,
                err::E0103,
                format!(
                    "unknown variant `{}` on sum `{}`",
                    self.interner.resolve(variant),
                    self.interner.resolve(sum)
                ),
                "hover the sum type to see its variants",
            );
        }
        for (payload, local) in fields {
            let ty = layout.and_then(|v| v.fields.iter().find(|(n, _)| n == payload));
            if ty.is_none() && layout.is_some() {
                self.report_type(
                    at,
                    err::E0103,
                    format!(
                        "variant `{}` has no payload field `{}`",
                        self.interner.resolve(variant),
                        self.interner.resolve(*payload)
                    ),
                    "use a field declared on that variant",
                );
            }
            // Like every local that starts with a value read from a place.
            let ty = ty.map_or(unknown, |(_, ty)| self.plain(*ty));
            self.bind_local(*local, ty, false, at, SymbolKind::Local);
        }
    }

    fn check_select_arm(
        &mut self,
        source: &Expr,
        body: &Expr,
        want: Use,
        types: &mut Vec<(TypeId, Span)>,
    ) {
        let (target, source) = match source {
            Expr::Assign { target, value, .. } => (Some(target.as_ref()), value.as_ref()),
            _ => (None, source),
        };
        let ty = self.check_expr(source, None);
        self.push_scope();
        let it = self.interner.intern("it");
        self.bind(it, ty, false, source.span());
        if let Some(Expr::Ident(name, at)) = target {
            let storage = self.storage_for_type(ty, false);
            self.record_symbol(*name, ty, false, storage, *at, SymbolKind::Local);
            self.bind(*name, ty, false, *at);
        }
        self.check_arm(body, want, types);
        self.pop_scope();
    }

    /// Multi-subject `when (e1, e2, …)`: type and trait tables, and sum-tag matrices.
    pub(super) fn check_multi_when(
        &mut self,
        subjects: &[Expr],
        arms: &[WhenArm],
        span: Span,
        want: Use,
        types: &mut Vec<(TypeId, Span)>,
    ) -> bool {
        let subject_tys: Vec<TypeId> = subjects.iter().map(|s| self.check_expr(s, None)).collect();
        let open = subject_tys.iter().any(|ty| {
            matches!(
                self.kind(*ty),
                TypeKind::Infer | TypeKind::TraitBound { .. } | TypeKind::Named(_)
            )
        });
        let mut has_else = false;
        let mut seen: Vec<(Vec<u8>, Vec<ArmCol>, Span)> = Vec::new();
        for arm in arms {
            match &arm.pattern {
                WhenPattern::Else => {
                    has_else = true;
                    self.check_arm(&arm.body, want, types);
                }
                WhenPattern::Tuple { elems, span: at } => {
                    if elems.len() != subjects.len() {
                        self.report_type(
                            *at,
                            err::E0201,
                            format!(
                                "tuple when-arm has {} pattern(s) but subject has {}",
                                elems.len(),
                                subjects.len()
                            ),
                            "match the subject arity: `when (a, b) { (P1, P2) => … }`",
                        );
                    }
                    self.push_scope();
                    let mut ranks = Vec::with_capacity(elems.len());
                    for (i, elem) in elems.iter().enumerate() {
                        ranks.push(self.check_tuple_pattern(elem, subject_tys.get(i).copied()));
                    }
                    // Ambiguous arm ranking (E0205) when two arms have incomparable ranks, unless
                    // they provably never meet or an earlier arm already claims their overlap.
                    let cols: Vec<ArmCol> = elems.iter().map(|e| self.arm_col(e)).collect();
                    self.check_arm_order(&ranks, &cols, &seen, *at);
                    seen.push((ranks, cols, *at));
                    self.check_arm(&arm.body, want, types);
                    self.pop_scope();
                }
                _ => {
                    self.report_type(
                        arm.span,
                        err::E0201,
                        "multi-subject `when` arms must be tuple patterns `(P1, P2, …)`",
                        "write `(VariantA, VariantB) => …` or `(T1, T2) => …`",
                    );
                    self.check_arm(&arm.body, want, types);
                }
            }
        }
        if open && !has_else {
            self.report_type(
                span,
                err::E0201,
                "open multi-method `when` (trait/`_` subjects) requires an `else` arm",
                "add `else => …` as the catch-all specialization",
            );
        }
        if has_else || open {
            return true;
        }
        let missing = self.uncovered(&subject_tys, &seen);
        let sums = |ty: &TypeId| matches!(self.kind(*ty), TypeKind::Sum { .. });
        if !missing.is_empty() && subject_tys.iter().all(sums) {
            let mut shown: Vec<String> = missing.iter().take(3).cloned().collect();
            if missing.len() > shown.len() {
                shown.push(format!("{} more", missing.len() - shown.len()));
            }
            self.report_type(
                span,
                err::E0202,
                format!("non-exhaustive `when`; missing {}", shown.join(", ")),
                "cover every combination, or add an `else => …` arm",
            );
            return true;
        }
        missing.is_empty()
    }

    /// Returns the pattern's specificity.
    fn check_tuple_pattern(&mut self, pattern: &WhenPattern, subject: Option<TypeId>) -> u8 {
        let rank = match pattern {
            WhenPattern::Expr(e) => match e {
                Expr::Ident(n, _) if self.interner.resolve(*n) == "_" => SpecRank::Unconstrained,
                e if let Some((_, is_trait)) = self.type_pattern(e) => {
                    self.check_type_pattern(e);
                    match is_trait {
                        true => SpecRank::Trait,
                        false => SpecRank::Concrete,
                    }
                }
                _ => {
                    match subject {
                        Some(ty) => self.check_pattern(e, ty),
                        None => {
                            let _ = self.check_expr(e, None);
                        }
                    }
                    match e {
                        Expr::NamedVariant { .. } => SpecRank::Variant,
                        _ => SpecRank::Concrete,
                    }
                }
            },
            WhenPattern::VariantBind {
                sum,
                variant,
                fields,
                span,
                ..
            } => {
                self.bind_payload(subject, *sum, *variant, fields, *span);
                SpecRank::Variant
            }
            _ => SpecRank::Unconstrained,
        };
        rank as u8
    }

    fn check_arm_order(
        &mut self,
        ranks: &[u8],
        cols: &[ArmCol],
        seen: &[(Vec<u8>, Vec<ArmCol>, Span)],
        at: Span,
    ) {
        let dominates = |a: &[u8], b: &[u8]| {
            a.iter().zip(b).all(|(a, b)| a >= b) && a.iter().zip(b).any(|(a, b)| a > b)
        };
        for (prior, prior_cols, prior_at) in seen {
            if prior.len() != ranks.len()
                || prior == ranks
                || dominates(prior, ranks)
                || dominates(ranks, prior)
            {
                continue;
            }
            let resolved =
                match ArmCol::intersect(prior_cols, cols, |name, ty| self.has_trait(ty, name)) {
                    Overlap::Disjoint => true,
                    Overlap::At(meet) => seen.iter().any(|(_, c, _)| ArmCol::owns(c, &meet)),
                    Overlap::Unknown => false,
                };
            if resolved {
                continue;
            }
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                at,
                err::E0205,
                "ambiguous multi-method `when` arms (neither dominates)",
                "add an arm above them for the values that both take",
            );
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                *prior_at,
                err::E0205,
                "competing multi-method `when` arm",
                "narrow one arm's patterns so it dominates the other",
            );
        }
    }

    /// The combinations of the subjects' variants that no arm takes. Only `_` takes all values of a
    /// type that is no sum.
    fn uncovered(&self, subjects: &[TypeId], arms: &[(Vec<u8>, Vec<ArmCol>, Span)]) -> Vec<String> {
        let mut rows: Vec<Vec<Option<SymId>>> = vec![Vec::new()];
        for ty in subjects {
            let cases: Vec<Option<SymId>> = match self.kind(*ty) {
                TypeKind::Sum { variants, .. } => variants.iter().map(|v| Some(v.name)).collect(),
                _ => vec![None],
            };
            let longer = |row: Vec<Option<SymId>>| {
                let longer = cases.iter().map(move |case| [&row[..], &[*case]].concat());
                longer.collect::<Vec<_>>()
            };
            rows = rows.into_iter().flat_map(longer).collect();
        }
        rows.retain(|row| {
            !arms.iter().any(|(_, cols, _)| {
                let takes = |(col, case): (&ArmCol, &Option<SymId>)| match col {
                    ArmCol::Any => true,
                    ArmCol::Variant(_, name) => *case == Some(*name),
                    _ => false,
                };
                cols.len() == row.len() && cols.iter().zip(row).all(takes)
            })
        });
        let shown = |row: &Vec<Option<SymId>>| {
            let cases = row.iter().map(|case| match case {
                Some(name) => self.interner.resolve(*name),
                None => "_",
            });
            format!("`({})`", cases.collect::<Vec<_>>().join(", "))
        };
        rows.iter().map(shown).collect()
    }
}
