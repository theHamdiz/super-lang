//! `#simd`: may the steps of a loop run side by side?

use crate::ast::{Expr, Stmt};
use crate::walk::{Rewrite, walk_expr, walk_stmt};
use super_core::Span;

/// What keeps the steps of the loop `stmt` from running side by side, and where.
pub(super) fn obstacle(stmt: &Stmt) -> Option<(Span, &'static str)> {
    let Stmt::Each { body, .. } = stmt else {
        return None;
    };
    let mut search = Search(None);
    search.block(&mut body.clone());
    search.0
}

struct Search(Option<(Span, &'static str)>);

impl Search {
    fn found(&mut self, span: Span, why: &'static str) {
        self.0.get_or_insert((span, why));
    }
}

impl Rewrite for Search {
    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Break(span) | Stmt::Return(_, span) => {
                self.found(*span, "this ends the loop early");
            }
            Stmt::Fail(_, span) | Stmt::Panic(_, span) => {
                self.found(*span, "this ends the function early");
            }
            Stmt::Each { span, .. } | Stmt::While { span, .. } | Stmt::Loop { span, .. } => {
                self.found(*span, "there is another loop inside");
            }
            Stmt::Scope { span, .. } => self.found(*span, "this starts tasks"),
            other => walk_stmt(self, other),
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Await(_, span) | Expr::Spawn { span, .. } | Expr::Chan { span, .. } => {
                self.found(*span, "this waits for or starts tasks");
            }
            Expr::Panic { span, .. } => self.found(*span, "this ends the function early"),
            Expr::Text(_, span) => self.found(*span, "this makes text"),
            other => walk_expr(self, other),
        }
    }
}
