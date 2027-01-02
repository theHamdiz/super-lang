//! Which variables a piece of code may store to.

use super::*;

#[derive(Default)]
pub(super) struct Changes {
    /// Passed on as `@name`.
    pub(super) lent: HashSet<SymId>,
    /// `name = …`, in any of its forms.
    pub(super) assigned: HashSet<SymId>,
    /// `it = …` or `@it`.
    pub(super) it: bool,
    /// A field or an element, of whatever it is.
    part: bool,
    /// A jump that leaves the code, or that may.
    jump: bool,
    /// `#invariant` or `#decreases`.
    claim: bool,
    /// Code that runs while compiling is still there. What it leaves is looked at later.
    is_written: bool,
}

/// Does `body` store something else in the variable `name`, or lend it to somebody who may?
pub fn may_replace(body: &FnBody, name: SymId) -> bool {
    let changes = match body {
        FnBody::Block(block) => Changes::of_block(block),
        FnBody::Expr(expr) => Changes::of_expr(expr),
    };
    changes.assigned.contains(&name) || changes.lent.contains(&name)
}

/// What `expr` does by itself besides giving a value, if it does. `super verify` evaluates it and
/// programs do not, so that would make two different programs. The functions that it calls are
/// looked after when the law runs. `is_written`: as it stands in the file, where macros and code
/// that runs while compiling are not replaced yet.
pub(crate) fn more_than_a_look(expr: &Expr, is_written: bool) -> Option<&'static str> {
    let mut changes = Changes {
        is_written,
        ..Changes::default()
    };
    changes.expr(expr);
    if changes.it || changes.part || !changes.assigned.is_empty() || !changes.lent.is_empty() {
        Some("changes a variable")
    } else if changes.claim {
        Some("has a claim about a loop in it")
    } else {
        changes.jump.then_some("jumps somewhere else")
    }
}

impl Changes {
    pub(super) fn of_expr(expr: &Expr) -> Self {
        let mut changes = Self::default();
        changes.expr(expr);
        changes
    }

    pub(super) fn of_block(block: &Block) -> Self {
        let mut changes = Self::default();
        changes.block(block);
        changes
    }

    fn block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
    }

    fn blocks<'a>(&mut self, blocks: impl IntoIterator<Item = &'a Block>) {
        for block in blocks {
            self.block(block);
        }
    }

    fn exprs<'a>(&mut self, exprs: impl IntoIterator<Item = &'a Expr>) {
        for expr in exprs {
            self.expr(expr);
        }
    }

    fn target(&mut self, target: &Expr) {
        match target {
            Expr::Ident(name, _) => {
                self.assigned.insert(*name);
            }
            Expr::It(_) => self.it = true,
            _ => self.part = true,
        }
        self.expr(target);
    }

    fn pattern(&mut self, pattern: &WhenPattern) {
        match pattern {
            WhenPattern::Expr(e) | WhenPattern::After(e) => self.expr(e),
            WhenPattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern(elem);
                }
            }
            WhenPattern::Else | WhenPattern::VariantBind { .. } => {}
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Binding(b) => {
                self.assigned.insert(b.name);
                self.expr(&b.value);
            }
            Stmt::Destructure { fields, value, .. } => {
                self.assigned.extend(fields.iter().map(|(_, local)| *local));
                self.expr(value);
            }
            Stmt::Expr(e) => self.expr(e),
            Stmt::Claim { value, .. } => {
                self.claim = true;
                self.expr(value);
            }
            Stmt::Fail(e, _) => {
                self.jump = true;
                self.expr(e);
            }
            Stmt::Return(e, _) => {
                self.jump = true;
                self.exprs(e);
            }
            Stmt::Panic(e, _) => self.exprs(e),
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                self.expr(cond);
                self.block(else_block);
            }
            Stmt::Each {
                iter,
                mutable,
                body,
                ..
            } => {
                if *mutable {
                    match iter {
                        Expr::Ident(name, _) => {
                            self.lent.insert(*name);
                        }
                        Expr::It(_) => self.it = true,
                        _ => self.part = true,
                    }
                }
                self.expr(iter);
                self.block(body);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Stmt::Loop { body, .. } | Stmt::Scope { body, .. } => self.block(body),
            Stmt::Break(_) | Stmt::Continue(_) => self.jump = true,
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                for target in targets {
                    self.target(target);
                }
                self.exprs(values);
            }
            Stmt::Guarded { stmt, cond, .. } => {
                self.expr(cond);
                self.stmt(stmt);
            }
            Stmt::When { subjects, arms, .. } => {
                self.exprs(subjects);
                for arm in arms {
                    self.pattern(&arm.pattern);
                    self.expr(&arm.body);
                }
            }
            Stmt::Comptime(_) if self.is_written => {}
            Stmt::Comptime(stmt) => match stmt {
                ComptimeStmt::Block(body, _) => self.block(body),
                ComptimeStmt::If {
                    cond,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(cond);
                    self.block(then_block);
                    self.blocks(else_block);
                }
                ComptimeStmt::Each { iter, body, .. } => {
                    self.expr(iter);
                    self.block(body);
                }
            },
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Applied { expr, .. } => self.expr(expr),
            Expr::Ident(..)
            | Expr::Int(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::None(_)
            | Expr::Embed { .. }
            | Expr::It(_)
            | Expr::IndexIdent(_)
            | Expr::ErrIdent(_)
            | Expr::ComptimeRef { .. }
            | Expr::GoalType(_)
            | Expr::MacroCall(_) => {}
            Expr::ComptimeIf { .. } | Expr::ComptimeBlock { .. } | Expr::ComptimeEach { .. }
                if self.is_written => {}
            Expr::Unary { op, expr, .. } => {
                if *op == UnOp::MutRef {
                    match expr.as_ref() {
                        Expr::Ident(name, _) => {
                            self.lent.insert(*name);
                        }
                        Expr::It(_) => self.it = true,
                        _ => self.part = true,
                    }
                }
                self.expr(expr);
            }
            Expr::Assign { target, value, .. } => {
                self.target(target);
                self.expr(value);
            }
            Expr::Binary { left, right, .. } | Expr::Or { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Index { base, index, .. } => {
                self.expr(base);
                self.expr(index);
            }
            Expr::ComptimeField { base, field, .. } => {
                self.expr(base);
                self.expr(field);
            }
            Expr::ArrayRepeat { value, len, .. } => {
                self.expr(value);
                self.expr(len);
            }
            Expr::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            Expr::Slice {
                base, start, end, ..
            } => {
                self.expr(base);
                self.expr(start);
                self.expr(end);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.expr(cond);
                self.expr(then_expr);
                self.expr(else_expr);
            }
            Expr::Call { callee, args, .. } => {
                self.expr(callee);
                self.exprs(args);
            }
            Expr::Pipeline { base, args, .. } => {
                self.expr(base);
                self.exprs(args);
            }
            Expr::Array(args, _) | Expr::Text(args, _) | Expr::NamedVariant { args, .. } => {
                self.exprs(args)
            }
            Expr::Map(entries, _) => {
                for entry in entries {
                    if let MapKey::Expr(key) = &entry.key {
                        self.expr(key);
                    }
                    self.expr(&entry.value);
                }
            }
            Expr::Record(fields, _)
            | Expr::StructLit { fields, .. }
            | Expr::InferredStruct { fields, .. } => {
                self.exprs(fields.iter().map(|f| &f.value));
            }
            Expr::Field { base: e, .. }
            | Expr::Await(e, _)
            | Expr::Spawn { body: e, .. }
            | Expr::Chan { capacity: e, .. }
            | Expr::Shared { value: e, .. }
            | Expr::Duration { value: e, .. }
            | Expr::Quote { body: e, .. }
            | Expr::Splice { code: e, .. } => self.expr(e),
            Expr::Panic { message, .. } => self.exprs(message.as_deref()),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            }
            | Expr::ComptimeIf {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.expr(cond);
                self.block(then_block);
                self.blocks(else_block);
            }
            Expr::Block(body) | Expr::ComptimeBlock { body, .. } => self.block(body),
            Expr::OrErr { left, body, .. } => {
                self.expr(left);
                self.block(body);
            }
            Expr::ComptimeEach { iter, body, .. } => {
                self.expr(iter);
                self.block(body);
            }
            Expr::Lambda { body, .. } => {
                // Its jumps and loops are its own.
                let (jump, claim) = (self.jump, self.claim);
                match body.as_ref() {
                    FnBody::Expr(e) => self.expr(e),
                    FnBody::Block(b) => self.block(b),
                }
                (self.jump, self.claim) = (jump, claim);
            }
        }
    }
}
