//! Struct and record literals, fields, and assignment.

use super::fit::Fit;
use super::*;

impl SemanticAnalyzer<'_> {
    /// The struct a `.{…}` builds where `want` is expected.
    fn wanted_struct(&self, want: TypeId) -> Option<TypeId> {
        match self.kind(want) {
            TypeKind::Optional(inner) | TypeKind::Error(inner) => self.wanted_struct(*inner),
            TypeKind::Struct { name, .. } if !self.is_anonymous(*name) => Some(want),
            _ => None,
        }
    }

    pub(super) fn check_inferred_struct(
        &mut self,
        fields: &[RecordField],
        span: Span,
        want: Option<TypeId>,
    ) -> TypeId {
        match want.and_then(|want| self.wanted_struct(want)) {
            Some(ty) => {
                self.check_struct_fields(ty, fields, span);
                ty
            }
            None => self.check_record(fields),
        }
    }

    /// `{a: 1, b}`: a record whose type is its fields.
    pub(super) fn check_record(&mut self, fields: &[RecordField]) -> TypeId {
        let mut layout: Vec<FieldLayout> = Vec::with_capacity(fields.len());
        self.report_fields_twice(fields);
        let docs = self.interner.intern("");
        for f in fields {
            let ty = self.check_expr(&f.value, None);
            // Storing a stack borrow into a longer-lived record escapes.
            self.check_root_escape(&f.value, f.span);
            let Some(name) = f.name else { continue };
            layout.retain(|l| l.name != name);
            layout.push(FieldLayout {
                name,
                ty,
                offset: 0,
                private: false,
                required: true,
                file: f.span.file_index(),
                docs,
            });
        }
        self.typed.types.alloc_type(TypeKind::Struct {
            name: docs,
            fields: layout,
            size: 0,
            align: 8,
        })
    }

    fn report_fields_twice(&mut self, fields: &[RecordField]) {
        let names = fields.iter().filter_map(|f| Some((f.name?, f.span)));
        self.report_twice("this value has the field", names);
    }

    pub(super) fn check_struct_literal(
        &mut self,
        name: Option<SymId>,
        fields: &[RecordField],
        span: Span,
    ) -> TypeId {
        let Some(name) = name else {
            return self.check_record(fields);
        };
        self.mark_used(name);
        if let Some(&ty) = self.typed.structs.get(&name)
            && !self.typed.refined.contains_key(&ty)
        {
            self.check_struct_fields(ty, fields, span);
            return ty;
        }
        for f in fields {
            let _ = self.check_expr(&f.value, None);
        }
        let known = self.typed.structs.contains_key(&name);
        if self.report_hidden(name, span) {
            return self.builtin("_");
        }
        let name = self.interner.resolve(name).to_string();
        if known {
            self.report_type(
                span,
                err::E0201,
                format!("`{name}` has no fields"),
                format!("write the value itself, or `{name}.of(value)` to check it"),
            );
            return self.builtin("_");
        }
        self.report_type(
            span,
            err::E0101,
            format!("undefined type `{name}`"),
            "check the spelling, or import the module that declares it",
        );
        self.builtin("_")
    }

    fn check_struct_fields(&mut self, ty: TypeId, fields: &[RecordField], span: Span) {
        let TypeKind::Struct {
            name,
            fields: layout,
            ..
        } = self.kind(ty).clone()
        else {
            return;
        };
        let owner = self.interner.resolve(name).to_string();
        self.report_fields_twice(fields);
        for f in fields {
            let known = f.name.and_then(|n| layout.iter().find(|l| l.name == n));
            let _ = self.check_expr(&f.value, known.map(|l| l.ty));
            self.check_root_escape(&f.value, f.span);
            let Some(name) = f.name else { continue };
            let label = self.interner.resolve(name).to_string();
            let Some(field) = known else {
                let names = self.field_names(&layout);
                self.report_type(
                    f.span,
                    err::E0103,
                    format!("`{owner}` has no field `{label}`"),
                    format!("its fields are {names}"),
                );
                continue;
            };
            // Code that ran while compiling was checked where it stands.
            if self.is_hidden(field, f.span) && !self.computed.contains(&span_key(f.span)) {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    f.span,
                    err::E0104,
                    format!("field '{label}' on '{owner}' is file-private (marked with '-')"),
                    format!(
                        "remove `-{label}` from the literal or access it only from this module / `test` blocks"
                    ),
                );
            }
        }
        let missing: Vec<_> = layout
            .iter()
            .filter(|l| l.required && !fields.iter().any(|f| f.name == Some(l.name)))
            .map(|l| {
                let name = self.interner.resolve(l.name);
                (name.to_string(), self.type_name(l.ty))
            })
            .collect();
        if let Some((first, ty)) = missing.first() {
            let names: Vec<_> = missing.iter().map(|(n, _)| format!("`{n}`")).collect();
            let plural = if missing.len() == 1 { "" } else { "s" };
            self.report_type(
                span,
                err::E0201,
                format!("missing field{plural} {} in `{owner}`", names.join(", ")),
                format!("add `{first}: …` with a `{ty}`, or give the field a default in `{owner}`"),
            );
        }
    }

    fn field_names(&self, layout: &[FieldLayout]) -> String {
        let names: Vec<_> = layout
            .iter()
            .map(|l| format!("`{}`", self.interner.resolve(l.name)))
            .collect();
        names.join(", ")
    }

    /// Type of `base.field`, where `base` has the type `ty`.
    pub(super) fn field_type(&mut self, ty: TypeId, field: SymId, span: Span) -> TypeId {
        let label = self.interner.resolve(field).to_string();
        let unknown = self.builtin("_");
        match self.kind(ty).clone() {
            TypeKind::Struct { name, fields, .. } => {
                let owner = self.type_name(ty);
                if let Some(f) = fields.iter().find(|f| f.name == field) {
                    if self.is_hidden(f, span) {
                        self.diagnostics.error_code_help(
                            DiagnosticKind::Type,
                            span,
                            err::E0104,
                            format!(
                                "field '{label}' on '{owner}' is file-private (marked with '-')"
                            ),
                            "private fields are visible only in this module and `test` blocks; see the struct declaration",
                        );
                    }
                    return f.ty;
                }
                let names = self.field_names(&fields);
                let help = if self.method_family(name, field).is_some() {
                    format!("`{label}` is a method: call it with `()`")
                } else if self.has_constant(name, &label) {
                    format!("`{label}` belongs to the type: write `{owner}.{label}`")
                } else if fields.is_empty() {
                    "it has no fields".to_string()
                } else {
                    format!("its fields are {names}")
                };
                let message = if self.is_anonymous(name) {
                    format!("unknown field `{label}`")
                } else {
                    format!("unknown field `{label}` on `{owner}`")
                };
                self.report_type(span, err::E0103, message, help);
                unknown
            }
            TypeKind::TraitBound { .. } => {
                self.report_not_promised(ty, &label, span);
                unknown
            }
            TypeKind::Sum { name, variants, .. } => {
                // Payload field on a sum value, or Type.Variant via Field.
                if variants.iter().any(|v| v.name == field) {
                    return ty;
                }
                // Another variant may be there, without the field.
                let has =
                    |v: &VariantLayout| v.fields.iter().find(|(n, _)| *n == field).map(|f| f.1);
                let found: Vec<TypeId> = variants.iter().filter_map(has).collect();
                if let Some(&first) = found.first() {
                    let mut all = Some(first);
                    for ty in &found[1..] {
                        all = all.and_then(|all| self.join(all, *ty));
                    }
                    let ty = all.unwrap_or(unknown);
                    if found.len() == variants.len() || !self.is_known(ty) {
                        return ty;
                    }
                    if matches!(self.kind(ty), TypeKind::Optional(_)) {
                        return ty;
                    }
                    return self.typed.types.alloc_type(TypeKind::Optional(ty));
                }
                self.report_type(
                    span,
                    err::E0103,
                    format!(
                        "unknown variant or field `{label}` on `{}`",
                        self.interner.resolve(name)
                    ),
                    "use `Sum.Variant` / `Sum.Variant(args…)` constructors, or payload field names",
                );
                unknown
            }
            // `http.ok`, `ecs.World`: members of an imported module.
            TypeKind::Module { .. } => {
                if let Some(ty) = self.lookup_named_type(field) {
                    return ty;
                }
                if let Some(f) = self.typed.functions.get(&field) {
                    return f.ty;
                }
                self.typed.bindings.get(&field).map_or(unknown, |b| b.ty)
            }
            TypeKind::Optional(inner) | TypeKind::Error(inner) => {
                self.expect(ty, inner, span);
                unknown
            }
            TypeKind::Str | TypeKind::Array(_) | TypeKind::Bool | TypeKind::Func { .. } => {
                self.report_no_field(ty, &label, span)
            }
            _ if self.is_numeric(ty) => self.report_no_field(ty, &label, span),
            _ => unknown,
        }
    }

    /// Does the type `owner` have the constant `label`?
    fn has_constant(&mut self, owner: SymId, label: &str) -> bool {
        let name = format!("{}.{label}", self.interner.resolve(owner));
        let name = self.interner.intern(&name);
        self.typed.bindings.contains_key(&name)
    }

    fn report_no_field(&mut self, ty: TypeId, label: &str, span: Span) -> TypeId {
        let message = format!("unknown field `{label}` on `{}`", self.type_name(ty));
        let help = "only structs and records have fields; a method is called with `()`";
        self.report_type(span, err::E0103, message, help);
        self.builtin("_")
    }

    /// `target = value` and `target += value`. The value of the whole is what was stored, or
    /// the struct or array it was stored in.
    pub(super) fn check_assign(
        &mut self,
        op: AssignOp,
        target: &Expr,
        value: &Expr,
        span: Span,
    ) -> TypeId {
        let combine = op.combines();
        if let (None, Expr::It(_)) = (combine, target) {
            self.forget_it();
        }
        let mut base = target;
        while let Expr::Field { base: inner, .. }
        | Expr::Index { base: inner, .. }
        | Expr::Unary { expr: inner, .. } = base
        {
            base = inner;
        }
        if let Expr::Ident(_, span) = base {
            self.changed_name = Some(*span);
        }
        self.check_not_constant(target);
        let place = self.check_place(target);
        let Some(op) = combine else {
            if let Expr::Ident(name, _) = target
                && let Some(local) = self.find_local(*name)
            {
                // The value is computed while the variable still has its old one.
                let local = self.as_declared(*name, local);
                self.store_local(*name, &local, value);
                self.forget_present(*name);
                return self.assigned(target, local.ty);
            } else {
                let _ = self.check_expr(value, Some(place));
            }
            return self.assigned(target, place);
        };
        if matches!(target, Expr::Ident(..)) {
            // A compound assignment reads the variable too.
            let _ = self.check_expr(target, None);
        }
        let left = match *self.kind(place) {
            TypeKind::Shared(inner) => inner,
            _ => place,
        };
        if left != place
            && matches!(target, Expr::Unary { .. })
            && !matches!(op, BinOp::Add | BinOp::Sub)
        {
            let sign = super::ops::operator(op).0;
            self.report_type(
                span,
                err::E0201,
                format!("a `shared` cell changes with `+=` and `-=`, not with `{sign}=`"),
                "another task may change it between reading and storing; send the values through a channel",
            );
        }
        let grows = op == BinOp::Add && matches!(self.kind(left), TypeKind::Array(_));
        // `xs += [1]` adds floats to a list of floats.
        let hint =
            (grows && matches!(value, Expr::Array(..)) && self.holds_floats(left)).then_some(left);
        let mut got = self.check_expr(value, hint);
        if grows && self.fit(got, left) == Fit::Yes && !self.shape_known(got, left) {
            let local = match target {
                Expr::Ident(name, _) => self.find_local(*name).map(|local| local.span),
                _ => None,
            };
            let open = self.has_unknown(got);
            if !open || !local.is_some_and(|local| self.loosen(local, left)) {
                self.note_held(span_key(value.span()), got, left);
            }
            got = left;
        }
        let ty = self.arithmetic(op, (target, left), (value, got), span);
        match target {
            Expr::Ident(name, _) if self.find_local(*name).is_some() => {
                self.store_combined(*name, value.span(), span, ty);
            }
            _ if self.fit(ty, left) != Fit::Yes => {
                self.report_mismatch(got, left, value.span());
            }
            _ => self.note_held(span_key(span), ty, left),
        }
        // A `shared` cell gives its new number.
        self.assigned(target, left)
    }

    fn assigned(&self, target: &Expr, place: TypeId) -> TypeId {
        let holder = match target {
            Expr::Field { base, .. } | Expr::Index { base, .. } => base,
            _ => return place,
        };
        let known = self.typed.expr_types.get(&span_key(holder.span()));
        known.copied().unwrap_or_else(|| self.builtin("_"))
    }

    /// Type of the place `target` names.
    pub(super) fn check_place(&mut self, target: &Expr) -> TypeId {
        if !super::is_place(target) {
            let message = match target {
                Expr::None(_) => "`none` is a value, not a name",
                Expr::Bool(..) => "`true` and `false` are values, not names",
                _ => "nothing keeps what is assigned here",
            };
            self.report_type(
                target.span(),
                err::E0301,
                message.to_string(),
                "only a variable, a field or an element can get a new value",
            );
        }
        match target {
            Expr::Ident(name, span) => match self.find_binding(*name) {
                Some(binding) => {
                    self.record_reference(*name, *span, binding.span);
                    binding.ty
                }
                None => self.lookup_binding(*name, *span),
            },
            Expr::Field { base, field, span } => {
                let ty = self.check_expr(base, None);
                if let TypeKind::Struct { name, fields, .. } = self.kind(ty)
                    && self.is_anonymous(*name)
                    && !fields.iter().any(|f| f.name == *field)
                {
                    let help = "a record has the fields it was written with; use a map, `{\"key\": value}`, for keys that come later";
                    let message = format!("unknown field `{}`", self.interner.resolve(*field));
                    self.report_type(*span, err::E0103, message, help);
                    return self.builtin("_");
                }
                self.stored_field(ty, *field, *span)
            }
            Expr::It(_) => {
                let ty = self.check_expr(target, None);
                self.place_type(target).unwrap_or(ty)
            }
            Expr::Index { base, index, span } => {
                let ty = self.check_index(base, index);
                let holder = self.typed.expr_types.get(&span_key(base.span())).copied();
                if let Some(TypeKind::Map { value, .. }) = holder.map(|t| self.kind(t)) {
                    return *value;
                }
                if let Some(ty) = holder
                    && let TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } =
                        self.kind(ty)
                    && !self.is_anonymous(*name)
                {
                    let name = self.type_name(ty);
                    self.report_type(
                        *span,
                        err::E0201,
                        format!("a `{name}` has no elements to assign"),
                        "set a field by its name, as in `value.field = 1`",
                    );
                }
                if holder.is_some_and(|t| matches!(self.kind(t), TypeKind::Str)) {
                    self.report_type(
                        *span,
                        err::E0201,
                        "the characters of a `str` cannot be assigned",
                        "build a new `str` from slices: `text[0..i] + new + text[i + 1..text.len]`",
                    );
                }
                ty
            }
            _ => self.check_expr(target, None),
        }
    }

    /// What may be stored in `base.field`, where `base` has the type `ty`.
    fn stored_field(&mut self, ty: TypeId, field: SymId, span: Span) -> TypeId {
        let cases = match self.kind(ty) {
            TypeKind::Map { value, .. } => return *value,
            TypeKind::Sum { variants, .. } => variants.iter().flat_map(|v| &v.fields),
            _ => return self.field_type(ty, field, span),
        };
        let mut found: Vec<TypeId> = cases.filter(|f| f.0 == field).map(|f| f.1).collect();
        found.dedup();
        match found[..] {
            [] => self.field_type(ty, field, span),
            [one] => one,
            // Which case the value is shows only when the program runs.
            _ => {
                let (label, ty) = (self.interner.resolve(field), self.type_name(ty));
                let message = format!("the cases of `{ty}` have a `{label}` of several types");
                let help = "make the new value in a `when`, where its case is known";
                self.report_type(span, err::E0201, message, help);
                self.builtin("_")
            }
        }
    }

    /// `name = value` for a local that exists.
    pub(super) fn store_local(&mut self, name: SymId, local: &BindingInfo, value: &Expr) {
        self.mark_set(name, local);
        if self.int_values.contains_key(&local.span) {
            let ty = self.check_expr(value, None);
            self.store_computed(name, value.span(), ty);
        } else {
            let tested = self.typed.held.contains_key(&span_key(value.span()));
            let _ = self.check_expr(value, Some(local.ty));
            // To test every element takes longer for a long list, and nobody asked for it.
            if !tested && self.inferred_lists.contains(&local.span) {
                let numbers = match *self.kind(local.ty) {
                    TypeKind::Array(item) => self.is_numeric(item),
                    _ => false,
                };
                let key = span_key(value.span());
                let open = self.typed.expr_types.get(&key).copied();
                let open = open.is_none_or(|got| self.has_unknown(got));
                if !numbers && open && self.typed.held.remove(&key).is_some() {
                    self.loose.insert(local.span);
                }
            }
        }
    }

    /// Store a value of type `ty` in a local. One that holds a float anywhere holds floats
    /// everywhere, so `t = 0` followed by `t = t + 0.5` starts at `0.0`. That does not apply to
    /// a local whose type is written down.
    pub(super) fn store_computed(&mut self, name: SymId, value: Span, ty: TypeId) {
        self.store_combined(name, value, value, ty);
    }

    /// `name += value`: `result` stands for what is stored.
    fn store_combined(&mut self, name: SymId, value: Span, result: Span, ty: TypeId) {
        self.forget_present(name);
        let Some(local) = self.find_local(name) else {
            return;
        };
        self.mark_set(name, &local);
        let inferred_int = self.int_values.contains_key(&local.span);
        let fraction = matches!(self.kind(ty), TypeKind::F32 | TypeKind::F64)
            || self.fractions.contains(&span_key(value));
        if !inferred_int || !fraction {
            if self.expect(ty, local.ty, value) == ty {
                if !inferred_int {
                    self.note_held(span_key(result), ty, local.ty);
                }
                self.note_to_float(span_key(value), ty, local.ty);
            }
            if inferred_int && self.is_int(ty) {
                self.note_int_value(local.span, value, ty);
            }
            if inferred_int && !self.is_known(ty) {
                // `t = 0` and later a value that nothing is known about.
                self.retype(name, ty);
            }
            return;
        }
        let float = self.builtin("f64");
        for (key, got) in self.int_values.remove(&local.span).unwrap_or_default() {
            self.note_to_float(key, got, float);
        }
        self.retype(name, ty);
    }

    fn retype(&mut self, name: SymId, ty: TypeId) {
        let scope = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(&name));
        if let Some(info) = scope {
            info.ty = ty;
        }
    }

    /// `a, b = b, a`: every value is computed before the first is stored.
    pub(super) fn check_multi_assign(&mut self, targets: &[Expr], values: &[Expr], span: Span) {
        let types: Vec<TypeId> = values.iter().map(|v| self.check_expr(v, None)).collect();
        if targets.len() != values.len() {
            self.report_type(
                span,
                err::E0201,
                format!(
                    "{} names on the left, but {} value{} on the right",
                    targets.len(),
                    values.len(),
                    if values.len() == 1 { "" } else { "s" }
                ),
                "give one value for each name",
            );
        }
        for (target, (value, &ty)) in targets.iter().zip(values.iter().zip(&types)) {
            match target {
                Expr::Ident(name, at) => {
                    if let Some(local) = self.find_local(*name) {
                        self.record_reference(*name, *at, local.span);
                        self.store_computed(*name, value.span(), ty);
                    } else if self.root_mutable.contains(name) {
                        let place = self.check_place(target);
                        let _ = self.settle(ty, place, value);
                    } else {
                        let ty = self.held(value, ty);
                        let ty = self.inferred(*at, ty);
                        self.bind_local(*name, ty, true, *at, SymbolKind::Local);
                        self.note_int_value(*at, value.span(), ty);
                    }
                }
                _ => {
                    self.check_not_constant(target);
                    let place = self.check_place(target);
                    let _ = self.settle(ty, place, value);
                }
            }
        }
    }

    /// Type of a variable without a declared type that starts as `value`.
    pub(super) fn held(&mut self, value: &Expr, ty: TypeId) -> TypeId {
        if self.is_void(ty) {
            self.report_type(
                value.span(),
                err::E0201,
                "this expression gives no value",
                "remove the `name =`, or end the expression with a value",
            );
        }
        // `found = none` says nothing about what is stored later.
        if self.is_void(ty) || self.is_never(ty) || matches!(value, Expr::None(_)) {
            return self.builtin("_");
        }
        ty
    }

    /// A parameter or local, but not a module-level binding.
    pub(super) fn find_local(&self, name: SymId) -> Option<BindingInfo> {
        self.scopes[1..]
            .iter()
            .rev()
            .find_map(|scope| scope.get(&name))
            .cloned()
    }
}
