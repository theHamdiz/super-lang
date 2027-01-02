//! `x != none` tells that `x` is present: where that holds, a `T?` local counts as a `T`.

use super::*;

/// The local that `expr` is. `it` has a node of its own.
fn local(expr: &Expr, it: SymId) -> Option<SymId> {
    match expr {
        Expr::Ident(name, _) => Some(*name),
        Expr::It(_) => Some(it),
        _ => None,
    }
}

/// The names that are present when `cond` turns out to be `truth`.
fn present(cond: &Expr, truth: bool, it: SymId, out: &mut Vec<SymId>) {
    match cond {
        Expr::Binary {
            op, left, right, ..
        } => match (op, truth) {
            (BinOp::And, true) | (BinOp::Or, false) => {
                present(left, truth, it, out);
                present(right, truth, it, out);
            }
            (BinOp::Ne, true) | (BinOp::Eq, false) => match (left.as_ref(), right.as_ref()) {
                (value, Expr::None(_)) | (Expr::None(_), value) => out.extend(local(value, it)),
                _ => {}
            },
            _ => {}
        },
        Expr::Unary {
            op: UnOp::Not,
            expr,
            ..
        } => present(expr, !truth, it, out),
        Expr::Unary {
            op: UnOp::Look,
            expr,
            ..
        } => present(expr, truth, it, out),
        _ => {}
    }
}

impl SemanticAnalyzer<'_> {
    /// From here to the end of the innermost scope, `cond` is known to be `truth`.
    pub(super) fn assume(&mut self, cond: &Expr, truth: bool) {
        let mut names = Vec::new();
        let it = self.interner.intern("it");
        present(cond, truth, it, &mut names);
        for name in names {
            let Some(local) = self.find_local(name) else {
                continue;
            };
            let TypeKind::Optional(inner) = *self.kind(local.ty) else {
                continue;
            };
            let key = (name, local.span);
            self.optionals.entry(key).or_insert(local.ty);
            self.bind(name, inner, local.mutable, local.span);
        }
    }

    /// Run `check` where `cond` is known to be `truth`.
    pub(super) fn assuming<T>(
        &mut self,
        cond: &Expr,
        truth: bool,
        check: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.push_scope();
        self.assume(cond, truth);
        let out = check(self);
        self.pop_scope();
        out
    }

    /// At the start of a loop, what its body stores to may be absent: that can be the second
    /// round.
    pub(super) fn forget_changed(&mut self, body: &Block) {
        if self.optionals.is_empty() {
            return;
        }
        let changes = changes::Changes::of_block(body);
        for name in changes.assigned.union(&changes.lent) {
            self.forget_present(*name);
        }
        if changes.it {
            self.forget_it();
        }
    }

    pub(super) fn forget_it(&mut self) {
        let it = self.interner.intern("it");
        self.forget_present(it);
    }

    /// The local as it is declared, whether it is known to be present or not.
    pub(super) fn as_declared(&self, name: SymId, mut local: BindingInfo) -> BindingInfo {
        if let Some(ty) = self.optionals.get(&(name, local.span)) {
            local.ty = *ty;
        }
        local
    }

    /// The local is stored to: it can be absent again.
    pub(super) fn forget_present(&mut self, name: SymId) {
        let Some(local) = self.find_local(name) else {
            return;
        };
        let Some(ty) = self.optionals.remove(&(name, local.span)) else {
            return;
        };
        for scope in &mut self.scopes {
            if let Some(info) = scope.get_mut(&name)
                && info.span == local.span
            {
                info.ty = ty;
            }
        }
    }
}
