//! Assignments to `state`.
//!
//! `x = value` in a function normally makes a local. When `x` is a `state` of the same file it
//! changes the state instead, so this pass turns such bindings into assignments before
//! semantic analysis. A parameter or loop variable of the same name still hides the state,
//! and `x: T = value` always makes a local. A macro stores to the states of its own file.

use crate::ast::{
    AssignOp, Binding, Block, ComptimeStmt, Expr, FnBody, Item, MapKey, Module, Stmt, UnOp,
    WhenPattern,
};
use std::collections::{HashMap, HashSet};
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId, err};

pub(crate) fn resolve_assignments(
    module: &mut Module,
    stores: &HashMap<usize, HashSet<SymId>>,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    // Modules are merged by now, and a `state` belongs to its own file.
    let mut files: HashMap<u32, HashSet<SymId>> = HashMap::new();
    for item in &module.items {
        if let Item::State(s) = item {
            let names = files.entry(s.span.file_index()).or_default();
            names.insert(s.name);
        }
    }
    if files.is_empty() {
        return;
    }
    let mut pass = Pass {
        files,
        interner,
        diagnostics,
        states: HashSet::new(),
        locals: HashSet::new(),
        in_task: false,
        temps: 0,
    };
    for (at, item) in module.items.iter_mut().enumerate() {
        let of_macros = stores.get(&at);
        match item {
            Item::Function(f) => pass.function(f, of_macros),
            Item::Struct(s) | Item::Extend(s) => {
                for m in &mut s.methods {
                    pass.function(m, of_macros);
                }
            }
            Item::Sum(s) => {
                for m in &mut s.methods {
                    pass.function(m, of_macros);
                }
            }
            Item::Test(t) => {
                if pass.enter(t.span, of_macros) {
                    pass.block(&mut t.body);
                }
            }
            Item::Binding(b) => {
                if pass.enter(b.span, of_macros) {
                    pass.expr(&mut b.value);
                }
            }
            _ => {}
        }
    }
}

struct Pass<'a> {
    /// The states of each file.
    files: HashMap<u32, HashSet<SymId>>,
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    /// Those of the file being rewritten, and the ones that macros store to.
    states: HashSet<SymId>,
    /// Names that hide a state here.
    locals: HashSet<SymId>,
    in_task: bool,
    temps: usize,
}

impl Pass<'_> {
    /// Start with something in the file of `span`. Is there any state to store to?
    fn enter(&mut self, span: Span, of_macros: Option<&HashSet<SymId>>) -> bool {
        let own = self.files.get(&span.file_index()).into_iter();
        self.states = own.chain(of_macros).flatten().copied().collect();
        self.locals.clear();
        !self.states.is_empty()
    }

    fn function(&mut self, f: &mut crate::ast::Function, of_macros: Option<&HashSet<SymId>>) {
        if self.enter(f.span, of_macros) {
            self.locals.extend(f.params.iter().map(|p| p.name));
            self.body(&mut f.body);
        }
    }

    fn body(&mut self, body: &mut FnBody) {
        match body {
            FnBody::Expr(e) => self.expr(e),
            FnBody::Block(b) => self.block(b),
        }
    }

    /// Run `inner` with `names` hiding the states of the same name.
    fn hiding(&mut self, names: impl IntoIterator<Item = SymId>, inner: impl FnOnce(&mut Self)) {
        let outer = self.locals.clone();
        self.locals.extend(names);
        inner(self);
        self.locals = outer;
    }

    fn is_state(&self, name: SymId) -> bool {
        self.states.contains(&name) && !self.locals.contains(&name)
    }

    /// Tasks work on a copy, so what they store in a state would be lost.
    fn check_task(&mut self, target: &Expr) {
        let mut root = target;
        while let Expr::Field { base, .. } | Expr::Index { base, .. } = root {
            root = base;
        }
        if let Expr::Ident(name, span) = root
            && self.in_task
            && self.is_state(*name)
        {
            let name = self.interner.resolve(*name).to_owned();
            self.diagnostics.error_code_help(
                DiagnosticKind::Mutation,
                *span,
                err::E0302,
                format!("a task cannot change the state `{name}`: it works on a copy"),
                "send the value through a channel, return it from the task, or use a `shared` cell",
            );
        }
    }

    fn assignment(&mut self, target: Expr, value: Expr) -> Stmt {
        self.check_task(&target);
        let span = target.span().merge(value.span());
        Stmt::Expr(Expr::Assign {
            op: AssignOp::Assign,
            target: Box::new(target),
            value: Box::new(value),
            span,
        })
    }

    /// What a block declares ends with it.
    fn block(&mut self, block: &mut Block) {
        self.hiding([], |this| this.open_block(block));
    }

    /// The statements of `#if` and `#{ … }` stand where they are written: what they declare stays.
    fn open_block(&mut self, block: &mut Block) {
        for stmt in std::mem::take(&mut block.stmts) {
            self.stmt(stmt, &mut block.stmts);
        }
    }

    fn stmt(&mut self, mut stmt: Stmt, out: &mut Vec<Stmt>) {
        match &mut stmt {
            Stmt::Binding(b) => {
                self.expr(&mut b.value);
                if b.ty.is_none() && !b.comptime && self.is_state(b.name) {
                    let name_len = self.interner.resolve(b.name).len() as u32;
                    let mut at = b.span;
                    at.hi = super_core::BytePos(at.lo.0 + name_len);
                    let value = std::mem::replace(&mut b.value, Expr::None(at));
                    let assignment = self.assignment(Expr::Ident(b.name, at), value);
                    out.push(assignment);
                    return;
                }
                if b.ty.is_some() {
                    self.locals.insert(b.name);
                }
            }
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                for e in targets.iter_mut().chain(values.iter_mut()) {
                    self.expr(e);
                }
                let changes = |t: &Expr| matches!(t, Expr::Ident(name, _) if self.is_state(*name));
                if targets.iter().any(changes) && targets.len() == values.len() {
                    // Every value first, then the stores from left to right.
                    let mut stores = Vec::with_capacity(targets.len());
                    for (target, value) in targets.drain(..).zip(values.drain(..)) {
                        let span = value.span();
                        self.temps += 1;
                        let temp = self.interner.intern(&format!("_state_{}", self.temps));
                        out.push(binding(temp, value));
                        let value = Expr::Ident(temp, span);
                        stores.push(match target {
                            Expr::Ident(name, _) if !self.is_state(name) => binding(name, value),
                            target => self.assignment(target, value),
                        });
                    }
                    out.append(&mut stores);
                    return;
                }
            }
            Stmt::Guarded { stmt, cond, span } => {
                self.expr(cond);
                let inner = std::mem::replace(stmt.as_mut(), Stmt::Break(*span));
                let mut stmts = Vec::new();
                self.stmt(inner, &mut stmts);
                if stmts.len() == 1 {
                    *stmt.as_mut() = stmts.remove(0);
                } else {
                    let then_block = Block { stmts, span: *span };
                    let cond = std::mem::replace(cond, Expr::None(*span));
                    out.push(Stmt::Expr(Expr::If {
                        cond: Box::new(cond),
                        then_block,
                        else_block: None,
                        span: *span,
                    }));
                    return;
                }
            }
            Stmt::Destructure {
                fields,
                value,
                span,
            } => {
                self.expr(value);
                let mut stores = Vec::new();
                for (_, local) in fields {
                    if self.is_state(*local) {
                        self.temps += 1;
                        let temp = self.interner.intern(&format!("_state_{}", self.temps));
                        let target = Expr::Ident(std::mem::replace(local, temp), *span);
                        stores.push(self.assignment(target, Expr::Ident(temp, *span)));
                    }
                }
                out.push(stmt);
                out.append(&mut stores);
                return;
            }
            Stmt::Expr(e) | Stmt::Fail(e, _) | Stmt::Claim { value: e, .. } => self.expr(e),
            Stmt::Return(e, _) | Stmt::Panic(e, _) => {
                if let Some(e) = e {
                    self.expr(e);
                }
            }
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                self.expr(cond);
                self.block(else_block);
            }
            Stmt::Each {
                iter,
                bindings,
                body,
                ..
            } => {
                self.expr(iter);
                let names: Vec<_> = bindings.iter().map(|b| b.name).collect();
                self.hiding(names, |this| this.block(body));
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Stmt::Loop { body, .. } | Stmt::Scope { body, .. } => self.block(body),
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::When { subjects, arms, .. } => {
                for subject in subjects.iter_mut() {
                    self.expr(subject);
                }
                for arm in arms {
                    let mut names = Vec::new();
                    self.pattern(&mut arm.pattern, &mut names);
                    self.hiding(names, |this| this.expr(&mut arm.body));
                }
            }
            Stmt::Comptime(c) => match c {
                ComptimeStmt::Block(b, _) => self.open_block(b),
                ComptimeStmt::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    self.open_block(then_block);
                    if let Some(b) = else_block {
                        self.open_block(b);
                    }
                }
                ComptimeStmt::Each { name, body, .. } => {
                    self.hiding([*name], |this| this.block(body));
                }
            },
        }
        out.push(stmt);
    }

    fn pattern(&mut self, pattern: &mut WhenPattern, names: &mut Vec<SymId>) {
        match pattern {
            // `x = ch.recv() => …` binds `x` for the arm.
            WhenPattern::Expr(Expr::Assign { target, value, .. }) => {
                self.expr(value);
                if let Expr::Ident(name, _) = target.as_ref() {
                    names.push(*name);
                }
            }
            WhenPattern::Expr(e) | WhenPattern::After(e) => self.expr(e),
            WhenPattern::VariantBind { fields, .. } => {
                names.extend(fields.iter().map(|(_, local)| *local));
            }
            WhenPattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern(elem, names);
                }
            }
            WhenPattern::Else => {}
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Applied { expr, .. } => self.expr(expr),
            Expr::Assign { target, value, .. } => {
                self.expr(value);
                self.expr(target);
                if !matches!(
                    target.as_ref(),
                    Expr::Unary {
                        op: UnOp::MutRef,
                        ..
                    }
                ) {
                    self.check_task(target);
                }
            }
            Expr::Spawn { body, .. } => {
                let outer = std::mem::replace(&mut self.in_task, true);
                self.hiding([], |this| this.expr(body));
                self.in_task = outer;
            }
            Expr::Lambda { params, body, .. } => {
                let names: Vec<_> = params.iter().map(|p| p.name).collect();
                self.hiding(names, |this| this.body(body));
            }
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.expr(cond);
                self.block(then_block);
                if let Some(b) = else_block {
                    self.block(b);
                }
            }
            Expr::Block(b) => self.block(b),
            Expr::OrErr { left, body, .. } => {
                self.expr(left);
                self.block(body);
            }
            Expr::ComptimeBlock { body, .. } => self.block(body),
            Expr::ComptimeIf {
                then_block,
                else_block,
                ..
            } => {
                self.block(then_block);
                if let Some(b) = else_block {
                    self.block(b);
                }
            }
            Expr::ComptimeEach { name, body, .. } => {
                self.hiding([*name], |this| this.block(body));
            }
            Expr::Binary { left, right, .. }
            | Expr::Or { left, right, .. }
            | Expr::Range {
                start: left,
                end: right,
                ..
            }
            | Expr::Index {
                base: left,
                index: right,
                ..
            }
            | Expr::ArrayRepeat {
                value: left,
                len: right,
                ..
            } => {
                self.expr(left);
                self.expr(right);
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
            Expr::Unary { expr: e, .. }
            | Expr::Field { base: e, .. }
            | Expr::ComptimeField { base: e, .. }
            | Expr::Await(e, _)
            | Expr::Chan { capacity: e, .. }
            | Expr::Shared { value: e, .. }
            | Expr::Duration { value: e, .. } => self.expr(e),
            Expr::Call { callee, args, .. } => {
                self.expr(callee);
                self.exprs(args);
            }
            Expr::Pipeline { base, args, .. } => {
                self.expr(base);
                self.exprs(args);
            }
            Expr::NamedVariant { args, .. } | Expr::Array(args, _) | Expr::Text(args, _) => {
                self.exprs(args)
            }
            Expr::Map(entries, _) => {
                for entry in entries {
                    if let MapKey::Expr(key) = &mut entry.key {
                        self.expr(key);
                    }
                    self.expr(&mut entry.value);
                }
            }
            Expr::Record(fields, _)
            | Expr::StructLit { fields, .. }
            | Expr::InferredStruct { fields, .. } => {
                for field in fields {
                    self.expr(&mut field.value);
                }
            }
            Expr::Panic { message, .. } => {
                if let Some(e) = message {
                    self.expr(e);
                }
            }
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
            | Expr::Quote { .. }
            | Expr::Splice { .. }
            | Expr::ComptimeRef { .. }
            | Expr::GoalType(_)
            | Expr::MacroCall(_) => {}
        }
    }

    fn exprs(&mut self, exprs: &mut [Expr]) {
        for e in exprs {
            self.expr(e);
        }
    }
}

fn binding(name: SymId, value: Expr) -> Stmt {
    let docs = name;
    Stmt::Binding(Binding {
        exported: false,
        mutable: false,
        comptime: false,
        name,
        ty: None,
        span: value.span(),
        value,
        attrs: Vec::new(),
        docs,
    })
}
