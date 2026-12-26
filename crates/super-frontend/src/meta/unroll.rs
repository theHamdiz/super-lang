//! `#unroll(n)`: a loop of at most `n` steps, all known now, written out one after the other.
//! Any other loop stays a loop. The result is the same either way.

use super::*;

impl MetaEngine<'_> {
    /// The steps of the loop `stmt`, or `None` when it has to stay a loop.
    pub(super) fn unrolled(&mut self, most: u32, stmt: &Stmt) -> Option<Vec<Stmt>> {
        let Stmt::Each {
            mutable: false,
            parallel: false,
            iter,
            bindings,
            body,
            ..
        } = stmt
        else {
            return None;
        };
        let name = match bindings.as_slice() {
            [] => None,
            [one] if !one.component && !one.mutable => Some(one.name),
            _ => return None,
        };
        let values = self.few_values(iter, most)?;
        let mut check = Steps {
            it: None,
            index: 0,
            named: name.is_some(),
            inner: 0,
            stays: false,
        };
        check.block(&mut body.clone());
        if check.stays {
            return None;
        }
        let mut out = Vec::with_capacity(values.len());
        for (at, value) in values.into_iter().enumerate() {
            let mut body = body.clone();
            self.copy(&mut body);
            let mut steps = Steps {
                it: Some(value.clone()),
                index: at as i64,
                named: name.is_some(),
                inner: 0,
                stays: false,
            };
            steps.block(&mut body);
            if let Some(name) = name {
                body.stmts.insert(
                    0,
                    Stmt::Binding(Binding {
                        exported: false,
                        mutable: false,
                        comptime: false,
                        name,
                        ty: None,
                        span: value.span(),
                        value,
                        attrs: Vec::new(),
                        docs: self.interner.intern(""),
                    }),
                );
            }
            out.push(Stmt::Expr(Expr::Block(body)));
        }
        Some(out)
    }

    fn few_values(&mut self, iter: &Expr, most: u32) -> Option<Vec<Expr>> {
        match iter {
            Expr::Range { start, end, span } => {
                let (CtValue::Int(start), CtValue::Int(end)) =
                    (self.attempt(start)?, self.attempt(end)?)
                else {
                    return None;
                };
                if end.saturating_sub(start) > i64::from(most) {
                    return None;
                }
                let values = (start..end).map(|n| self.literal(CtValue::Int(n), *span).ok());
                values.collect()
            }
            Expr::Array(items, _) if items.len() <= most as usize => {
                let plain = |e: &Expr| {
                    matches!(
                        e,
                        Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::String(..)
                    )
                };
                items.iter().all(plain).then(|| items.clone())
            }
            _ => None,
        }
    }
}

/// Puts the values of one step into a loop body, or finds out that this cannot be done.
struct Steps {
    it: Option<Expr>,
    index: i64,
    /// `for x in …`: `it` belongs to a loop further out.
    named: bool,
    /// How many loops inside this one surround the current place.
    inner: u32,
    stays: bool,
}

/// Does `it` or `index` occur anywhere in what `visit` walks?
fn mentions(visit: impl FnOnce(&mut Mentions)) -> bool {
    let mut search = Mentions(false);
    visit(&mut search);
    search.0
}

/// Is `place` the element of the loop, or a part of it?
fn changes_it(place: &Expr) -> bool {
    match place {
        Expr::It(_) => true,
        Expr::Field { base, .. } | Expr::Index { base, .. } => changes_it(base),
        _ => false,
    }
}

struct Mentions(bool);

impl Rewrite for Mentions {
    fn expr(&mut self, expr: &mut Expr) {
        self.0 |= matches!(expr, Expr::It(_) | Expr::IndexIdent(_));
        walk_expr(self, expr);
    }
}

impl Rewrite for Steps {
    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Break(_) | Stmt::Continue(_) => self.stays |= self.inner == 0,
            Stmt::Each { iter, body, .. } => {
                self.expr(iter);
                // `it` in there may be the element of that loop.
                self.stays |= mentions(|m| m.block(body));
                self.inner += 1;
                self.block(body);
                self.inner -= 1;
            }
            Stmt::While { .. } | Stmt::Loop { .. } => {
                self.inner += 1;
                walk_stmt(self, stmt);
                self.inner -= 1;
            }
            Stmt::When { .. } => {
                self.stays |= mentions(|m| m.stmt(stmt));
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::It(_) if !self.named => {
                if let Some(it) = &self.it {
                    *expr = it.clone();
                }
            }
            Expr::IndexIdent(span) if self.it.is_some() => *expr = Expr::Int(self.index, *span),
            Expr::Assign { target, .. } => {
                self.stays |= changes_it(target);
                walk_expr(self, expr);
            }
            Expr::Unary {
                op: UnOp::MutRef,
                expr: place,
                ..
            } if changes_it(place) => self.stays = true,
            // `it` in the arguments may be the element that the method goes through.
            Expr::Pipeline { args, .. } => {
                self.stays |= args.iter_mut().any(|arg| mentions(|m| m.expr(arg)));
                walk_expr(self, expr);
            }
            Expr::Lambda { .. } => self.stays |= mentions(|m| walk_expr(m, expr)),
            _ => walk_expr(self, expr),
        }
    }
}
