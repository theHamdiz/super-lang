//! Values of blocks and branches, and results on every path of a function.
//!
//! A block that is used has the type of its last statement. `Never` means that control does not
//! reach its end; `Void` means that it ends without a value.

use super::*;

/// The function whose body is being checked.
#[derive(Default)]
pub(super) struct Results {
    /// Declared result type. `None` when there is none and the body decides.
    pub(super) want: Option<TypeId>,
    /// Types given to `return`.
    pub(super) found: Vec<TypeId>,
}

impl SemanticAnalyzer<'_> {
    pub(super) fn void(&self) -> TypeId {
        self.builtin("()")
    }

    pub(super) fn never(&self) -> TypeId {
        self.builtin("!")
    }

    pub(super) fn is_void(&self, ty: TypeId) -> bool {
        matches!(self.kind(ty), TypeKind::Void)
    }

    pub(super) fn is_never(&self, ty: TypeId) -> bool {
        matches!(self.kind(ty), TypeKind::Never)
    }

    /// Must a place of this type get a value? `none` will do for `T?`, and anything for `_`.
    pub(super) fn needs_value(&self, want: TypeId) -> bool {
        match *self.kind(want) {
            TypeKind::Infer
            | TypeKind::Void
            | TypeKind::Never
            | TypeKind::TypeMeta
            | TypeKind::Optional(_) => false,
            TypeKind::Error(inner) => self.needs_value(inner),
            _ => true,
        }
    }

    /// Check a function body. Returns the type of its result.
    pub(super) fn check_body(&mut self, body: &FnBody, want: Option<TypeId>, span: Span) -> TypeId {
        let outer = std::mem::replace(
            &mut self.results,
            Results {
                want,
                found: Vec::new(),
            },
        );
        let loops = std::mem::take(&mut self.loops);
        let tail = match body {
            FnBody::Expr(e) => {
                let ty = self.check_expr(e, want);
                self.check_root_escape(e, e.span());
                ty
            }
            FnBody::Block(block) => {
                let ty = self.check_result_block(block, want);
                let missing = want.filter(|w| {
                    let optional = matches!(*self.kind(*w), TypeKind::Optional(t)
                        if self.is_known(t));
                    optional || self.needs_value(*w)
                });
                if let Some(want) = missing.filter(|_| self.is_void(ty)) {
                    let at = block.stmts.last().map_or(span, stmt_span);
                    self.report_no_value(at, want);
                }
                ty
            }
        };
        self.loops = loops;
        let results = std::mem::replace(&mut self.results, outer);
        let mut ty = Some(tail);
        for found in results.found {
            ty = ty.and_then(|ty| self.join(ty, found));
        }
        ty.unwrap_or_else(|| self.builtin("_"))
    }

    fn report_no_value(&mut self, span: Span, want: TypeId) {
        if self.routes.contains_key(&want) {
            let void = self.void();
            self.report_mismatch(void, want, span);
            return;
        }
        let want = self.type_name(want);
        self.report_type(
            span,
            err::E0201,
            format!("expected `{want}`, but this path ends without a value"),
            format!("end every path with a `{want}` value, `return`, `fail` or `panic`"),
        );
    }

    /// `fail` needs a function whose result can be an error.
    pub(super) fn check_fail(&mut self, span: Span) {
        let Some(want) = self.results.want else {
            return;
        };
        if self.is_known(want)
            && !self.is_void(want)
            && !matches!(self.kind(want), TypeKind::Error(_))
        {
            let want = self.type_name(want);
            self.report_type(
                span,
                err::E0201,
                format!("`fail` in a function that returns `{want}`"),
                format!("declare the result `{want}!`, or stop the program with `panic`"),
            );
        }
    }

    pub(super) fn check_return(&mut self, value: Option<&Expr>, span: Span) {
        let want = self.results.want;
        let ty = match value {
            Some(e) => {
                let ty = self.check_expr(e, want);
                self.check_root_escape(e, span);
                ty
            }
            None => {
                if let Some(want) = want.filter(|w| self.needs_value(*w)) {
                    let want = self.type_name(want);
                    self.report_type(
                        span,
                        err::E0201,
                        format!("expected `{want}`, but `return` gives no value"),
                        format!("write `return` with a `{want}` value"),
                    );
                }
                self.void()
            }
        };
        self.results.found.push(ty);
    }

    /// Check a block whose value nobody uses. Returns whether control never reaches its end.
    pub(super) fn check_block(&mut self, block: &Block) -> bool {
        self.push_scope();
        let mut leaves = false;
        for stmt in &block.stmts {
            leaves |= self.check_stmt(stmt);
        }
        self.pop_scope();
        leaves
    }

    /// Check a block whose last statement is its value.
    pub(super) fn check_value_block(&mut self, block: &Block, want: Option<TypeId>) -> TypeId {
        self.check_tail(block, want, false)
    }

    /// The last expression of a function is an implicit `return`: the same escape rules hold.
    fn check_result_block(&mut self, block: &Block, want: Option<TypeId>) -> TypeId {
        self.check_tail(block, want, true)
    }

    fn check_tail(&mut self, block: &Block, want: Option<TypeId>, returned: bool) -> TypeId {
        let Some((last, rest)) = block.stmts.split_last() else {
            return self.void();
        };
        self.push_scope();
        let mut leaves = false;
        for stmt in rest {
            leaves |= self.check_stmt(stmt);
        }
        let ty = match last {
            Stmt::Expr(e) => {
                let ty = self.check_expr(e, want);
                if returned {
                    self.check_root_escape(e, e.span());
                }
                ty
            }
            Stmt::When {
                subjects,
                arms,
                span,
            } => self.check_when(subjects, arms, *span, Some(want)),
            Stmt::Scope { body, .. } => self.in_scope(|sema| sema.check_tail(body, want, returned)),
            other => {
                if self.check_stmt(other) {
                    self.never()
                } else {
                    self.void()
                }
            }
        };
        self.pop_scope();
        if leaves { self.never() } else { ty }
    }

    /// `scope { … }`: tasks spawned inside end before it does.
    pub(super) fn in_scope<T>(&mut self, body: impl FnOnce(&mut Self) -> T) -> T {
        self.scope_depth += 1;
        self.scope_mut_captures.push(HashSet::new());
        let out = body(self);
        self.scope_mut_captures.pop();
        self.scope_depth -= 1;
        out
    }

    /// One way through an `if`, a `when` or an `or`. `want` is `None` when nobody uses the value.
    pub(super) fn check_branch(&mut self, block: &Block, want: Option<Option<TypeId>>) -> TypeId {
        let Some(want) = want else {
            return if self.check_block(block) {
                self.never()
            } else {
                self.void()
            };
        };
        let ty = self.check_value_block(block, want);
        match want.filter(|w| self.is_void(ty) && self.needs_value(*w)) {
            Some(want) => {
                let at = block.stmts.last().map_or(block.span, stmt_span);
                self.report_no_value(at, want);
                self.builtin("_")
            }
            None => ty,
        }
    }

    pub(super) fn check_branch_expr(&mut self, e: &Expr, want: Option<Option<TypeId>>) -> TypeId {
        match want {
            Some(want) => self.check_expr(e, want),
            None => self.check_unused(e),
        }
    }

    /// Check an expression whose value nobody uses, so its branches need not agree.
    pub(super) fn check_unused(&mut self, e: &Expr) -> TypeId {
        let ty = match e {
            Expr::If {
                cond,
                then_block,
                else_block,
                span,
            } => self.check_if(cond, then_block, else_block.as_ref(), *span, None),
            Expr::Block(block) => self.check_branch(block, None),
            Expr::Or { left, right, .. } => {
                let _ = self.check_expr(left, None);
                let _ = self.check_unused(right);
                self.void()
            }
            Expr::OrErr { left, body, .. } => {
                let _ = self.check_or_err(left, body, None, left.span());
                self.void()
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.check_condition(cond);
                self.assuming(cond, true, |s| s.check_unused(then_expr));
                self.assuming(cond, false, |s| s.check_unused(else_expr));
                self.void()
            }
            _ => {
                let ty = self.check_expr(e, None);
                self.warn_ignored_error(e, ty);
                return ty;
            }
        };
        self.typed.expr_types.insert(span_key(e.span()), ty);
        ty
    }

    /// `save(x)` on a line of its own, where `save` may fail: nobody would learn of the error.
    fn warn_ignored_error(&mut self, e: &Expr, ty: TypeId) {
        if matches!(self.kind(ty), TypeKind::Error(_)) && e.span().expansion_mark() == 0 {
            self.diagnostics.warn_code_help(
                DiagnosticKind::Type,
                e.span(),
                err::E0307,
                "the error of this call is ignored",
                "handle it with `or err { … }`, or write `_ = …` to ignore it on purpose",
            );
        }
    }

    pub(super) fn check_if(
        &mut self,
        cond: &Expr,
        then_block: &Block,
        else_block: Option<&Block>,
        span: Span,
        want: Option<Option<TypeId>>,
    ) -> TypeId {
        self.check_condition(cond);
        let then_ty = self.assuming(cond, true, |s| s.check_branch(then_block, want));
        let Some(else_block) = else_block else {
            if self.is_never(then_ty) {
                self.leaving.insert(then_block.span);
            }
            // Leaving early is not a value, so `if x { return 1 }` has none either.
            if self.is_never(then_ty) || self.is_void(then_ty) {
                return self.void();
            }
            if let Some(Some(want)) = want
                && self.needs_value(want)
            {
                let want = self.type_name(want);
                self.report_type(
                    span,
                    err::E0201,
                    format!("expected `{want}`, but this `if` has no `else`"),
                    format!("add `else {{ … }}` with a `{want}` value"),
                );
                return self.builtin("_");
            }
            let void = self.void();
            return self.join(then_ty, void).unwrap_or(then_ty);
        };
        let else_ty = self.assuming(cond, false, |s| s.check_branch(else_block, want));
        let mut tails = Vec::new();
        block_tail(then_block, &mut tails);
        block_tail(else_block, &mut tails);
        let at = else_block.stmts.last().map_or(else_block.span, stmt_span);
        self.join_branches(&[(then_ty, span), (else_ty, at)], &tails, want.flatten())
    }

    /// The type of a value that comes from one of several branches. `tails` are the expressions
    /// that give it; the integers among them are converted when the others are floats.
    pub(super) fn join_branches(
        &mut self,
        branches: &[(TypeId, Span)],
        tails: &[&Expr],
        want: Option<TypeId>,
    ) -> TypeId {
        let mut all = self.never();
        for &(ty, span) in branches {
            if let Some(joined) = self.join(all, ty) {
                all = joined;
                continue;
            }
            if want.is_none() {
                let (first, other) = (self.type_name(all), self.type_name(ty));
                self.report_type(
                    span,
                    err::E0201,
                    format!("this branch gives `{other}`, but an earlier one gives `{first}`"),
                    "give both the same type; `name: _ = …` accepts a value of any type",
                );
            }
            return self.builtin("_");
        }
        if self.is_float(all) {
            for tail in tails {
                let key = span_key(tail.span());
                if let Some(&ty) = self.typed.expr_types.get(&key)
                    && self.is_int(ty)
                {
                    self.note_to_float(key, ty, all);
                }
            }
        }
        all
    }

    pub(super) fn check_or(
        &mut self,
        left: &Expr,
        right: &Expr,
        want: Option<TypeId>,
        whole: Span,
    ) -> TypeId {
        let left_ty = self.check_expr(left, None);
        self.reject_idle_or(left, left_ty);
        let value = self.handled(left_ty);
        // `.{…}` and `none` take their type from the value they replace.
        let hint = want.or_else(|| {
            let literal = matches!(right, Expr::InferredStruct { .. }) || self.is_bare_case(right);
            (literal && self.is_known(value)).then_some(value)
        });
        let right_ty = self.check_expr(right, hint);
        let left_value = match want {
            Some(want) => {
                // The left side may still be `none`, so the value is tested after the `or`.
                self.note_held(span_key(whole), value, want);
                self.convert(value, want, left)
            }
            None => value,
        };
        let mut tails = Vec::new();
        expr_tail(right, &mut tails);
        let branches = [(left_value, left.span()), (right_ty, right.span())];
        self.join_handled(branches, &tails, want)
    }

    /// `a == 1 or b == 2`: the right side of `or` stands in for a value that is missing, and
    /// `left` never is, so nothing would ever look at the right side.
    fn reject_idle_or(&mut self, left: &Expr, ty: TypeId) {
        // `x or y` in a copy for `str` may be needed in the one for `str?`. The function itself is
        // checked too.
        if self.in_copy || self.is_stand_in(ty) {
            return;
        }
        let help = match self.kind(ty) {
            TypeKind::Bool => "`||` is true if one of two conditions is",
            TypeKind::I8
            | TypeKind::I16
            | TypeKind::I32
            | TypeKind::I64
            | TypeKind::I128
            | TypeKind::U8
            | TypeKind::U16
            | TypeKind::U32
            | TypeKind::U64
            | TypeKind::F32
            | TypeKind::F64
            | TypeKind::Str
            | TypeKind::Array(_)
            | TypeKind::Struct { .. }
            | TypeKind::Sum { .. } => "remove `or` and what follows it",
            _ => return,
        };
        let shown = self.type_name(ty);
        let message =
            format!("this `{shown}` is never missing, so what follows `or` is never used");
        self.report_type(left.span(), err::E0309, message, help);
    }

    /// `left or err { … }`. `want` is `None` when nobody uses the value.
    pub(super) fn check_or_err(
        &mut self,
        left: &Expr,
        body: &Block,
        want: Option<Option<TypeId>>,
        whole: Span,
    ) -> TypeId {
        let mut left_ty = self.check_expr(left, None);
        if matches!(self.kind(left_ty), TypeKind::Optional(_)) {
            let shown = self.type_name(left_ty);
            self.report_type(
                left.span(),
                err::E0202,
                format!(
                    "`or err` handles an error, and a `{shown}` has none: it is a value or `none`"
                ),
                "write `or <default>` or `or { … }` for a value that may be missing",
            );
            left_ty = self.handled(left_ty);
        }
        self.push_scope();
        let name = self.interner.intern("err");
        let ty = self.builtin("str");
        self.bind(name, ty, false, left.span());
        self.record_symbol(
            name,
            ty,
            false,
            StorageClass::Register,
            left.span(),
            SymbolKind::Local,
        );
        let body_ty = self.check_branch(body, want);
        self.pop_scope();
        let Some(want) = want else {
            return self.void();
        };
        // An error is handled here. That there is no value is not one, and stays.
        let mut value = left_ty;
        while let TypeKind::Error(inner) = *self.kind(value) {
            value = inner;
        }
        let value = match want {
            Some(want) => {
                // The left side may still be `none`, so the value is tested after the `or`.
                self.note_held(span_key(whole), value, want);
                self.convert(value, want, left)
            }
            None => value,
        };
        let mut tails = Vec::new();
        block_tail(body, &mut tails);
        let at = body.stmts.last().map_or(body.span, stmt_span);
        self.join_handled([(value, left.span()), (body_ty, at)], &tails, want)
    }

    /// Both sides of an `or`; the left one is known to be present.
    fn join_handled(
        &mut self,
        branches: [(TypeId, Span); 2],
        tails: &[&Expr],
        want: Option<TypeId>,
    ) -> TypeId {
        let (left, at) = branches[0];
        // `parse(x) or "missing"`: a fallback of another kind makes the value dynamic.
        if self.join(left, branches[1].0).is_none() {
            return self.builtin("_");
        }
        let all = self.join_branches(&branches, tails, want);
        if self.is_int(left) {
            self.note_to_float(span_key(at), left, all);
        }
        all
    }

    /// The value inside `T?` or `T!`.
    fn handled(&self, ty: TypeId) -> TypeId {
        match *self.kind(ty) {
            TypeKind::Optional(inner) | TypeKind::Error(inner) => self.handled(inner),
            _ => ty,
        }
    }

    /// `when`, with or without a use for its value.
    pub(super) fn check_when(
        &mut self,
        subjects: &[Expr],
        arms: &[WhenArm],
        span: Span,
        want: Option<Option<TypeId>>,
    ) -> TypeId {
        let mut types = Vec::with_capacity(arms.len() + 1);
        let covered = if subjects.len() >= 2 {
            self.check_multi_when(subjects, arms, span, want, &mut types)
        } else {
            self.check_single_when(subjects.first(), arms, span, want, &mut types)
        };
        if !covered {
            types.push((self.void(), span));
        }
        if want.is_none() {
            let leaves = types.iter().all(|(ty, _)| self.is_never(*ty));
            return if leaves { self.never() } else { self.void() };
        }
        let needs = want.flatten().filter(|w| self.needs_value(*w));
        let gives = types
            .iter()
            .any(|(ty, _)| !self.is_void(*ty) && !self.is_never(*ty));
        if let Some(want) = needs.filter(|_| !covered && gives) {
            let want = self.type_name(want);
            self.report_type(
                span,
                err::E0201,
                format!("expected `{want}`, but this `when` gives no value if no arm matches"),
                format!("add `else => …` with a `{want}` value"),
            );
            return self.builtin("_");
        }
        let mut tails = Vec::new();
        for arm in arms {
            expr_tail(&arm.body, &mut tails);
        }
        self.join_branches(&types, &tails, want.flatten())
    }

    /// Add a local that is not tracked for "unused" warnings.
    pub(super) fn bind(&mut self, name: SymId, ty: TypeId, mutable: bool, span: Span) {
        // `_` only discards, so it takes a value of any type each time.
        let ty = match self.interner.resolve(name) {
            "_" => self.builtin("_"),
            _ => ty,
        };
        let info = BindingInfo {
            ty,
            exported: false,
            mutable,
            span,
        };
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, info);
        }
    }

    /// Add a local that the source names.
    pub(super) fn bind_local(
        &mut self,
        name: SymId,
        ty: TypeId,
        mutable: bool,
        span: Span,
        kind: SymbolKind,
    ) {
        let storage = match kind {
            SymbolKind::Const => StorageClass::ConstExpr,
            _ => self.storage_for_type(ty, false),
        };
        self.record_symbol(name, ty, mutable, storage, span, kind);
        self.bind(name, ty, mutable, span);
        self.track_definition(name, span, UsageKind::Local);
    }
}

pub(super) fn stmt_span(stmt: &Stmt) -> Span {
    match stmt {
        Stmt::Binding(b) => b.span,
        Stmt::Expr(e) => e.span(),
        Stmt::Return(_, span)
        | Stmt::Break(span)
        | Stmt::Continue(span)
        | Stmt::Fail(_, span)
        | Stmt::Panic(_, span)
        | Stmt::Claim { span, .. }
        | Stmt::Destructure { span, .. }
        | Stmt::Ensure { span, .. }
        | Stmt::Each { span, .. }
        | Stmt::While { span, .. }
        | Stmt::Loop { span, .. }
        | Stmt::MultiAssign { span, .. }
        | Stmt::Guarded { span, .. }
        | Stmt::When { span, .. }
        | Stmt::Scope { span, .. }
        | Stmt::Comptime(
            ComptimeStmt::Block(_, span)
            | ComptimeStmt::If { span, .. }
            | ComptimeStmt::Each { span, .. },
        ) => *span,
    }
}

/// The expressions whose value becomes the value of `block`.
pub(super) fn block_tail<'e>(block: &'e Block, out: &mut Vec<&'e Expr>) {
    match block.stmts.last() {
        Some(Stmt::Expr(e)) => expr_tail(e, out),
        Some(Stmt::Scope { body, .. }) => block_tail(body, out),
        Some(Stmt::When { arms, .. }) => arms.iter().for_each(|arm| expr_tail(&arm.body, out)),
        _ => {}
    }
}

pub(super) fn expr_tail<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
    match e {
        Expr::Block(block) => block_tail(block, out),
        Expr::If {
            then_block,
            else_block,
            ..
        } => {
            block_tail(then_block, out);
            if let Some(block) = else_block {
                block_tail(block, out);
            }
        }
        Expr::Ternary {
            then_expr,
            else_expr,
            ..
        } => {
            expr_tail(then_expr, out);
            expr_tail(else_expr, out);
        }
        _ => out.push(e),
    }
}
