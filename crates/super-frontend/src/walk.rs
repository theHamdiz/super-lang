//! One walk over every part of the syntax tree, for passes that rewrite it.
//!
//! A pass overrides the hooks it needs and calls the matching `walk_*` function to go on into
//! the children. The matches are exhaustive, so a new kind of node cannot be forgotten here.

use crate::ast::*;
use std::collections::HashSet;
use super_core::{Span, SymId};

pub trait Rewrite {
    fn expr(&mut self, expr: &mut Expr) {
        walk_expr(self, expr);
    }
    fn stmt(&mut self, stmt: &mut Stmt) {
        walk_stmt(self, stmt);
    }
    fn block(&mut self, block: &mut Block) {
        walk_block(self, block);
    }
    fn ty(&mut self, ty: &mut TypeExpr) {
        walk_type(self, ty);
    }
    fn pattern(&mut self, pattern: &mut WhenPattern) {
        walk_pattern(self, pattern);
    }
    fn arm(&mut self, arm: &mut WhenArm) {
        walk_arm(self, arm);
    }
    fn function(&mut self, f: &mut Function) {
        walk_function(self, f);
    }
    /// The position of any node.
    fn span(&mut self, _span: &mut Span) {}
    /// A name that a statement, loop, pattern or parameter list introduces.
    fn binder(&mut self, _name: &mut SymId) {}
    /// Any other name: a variable, function, type, field, method, case or key.
    fn word(&mut self, _name: &mut SymId) {}
}

/// `xs.map(step)`: may `step` be a function to call with each element? Not when it names the
/// element itself, as in `it * 2`, and not when it is a plain literal.
pub fn may_be_function(step: &Expr) -> bool {
    struct Names(bool);
    impl Rewrite for Names {
        fn expr(&mut self, expr: &mut Expr) {
            self.0 |= matches!(expr, Expr::It(_) | Expr::IndexIdent(_));
            walk_expr(self, expr);
        }
    }
    match step {
        Expr::Ident(..) | Expr::Lambda { .. } => true,
        Expr::Call { .. } | Expr::Pipeline { .. } | Expr::Field { .. } | Expr::Index { .. } => {
            let mut names = Names(false);
            names.expr(&mut step.clone());
            !names.0
        }
        _ => false,
    }
}

/// `xs.reduce(first, step)`: does `step` use the result so far, which has one of `names`? Not if it
/// is a function, or needs `index`, which a function does not get.
pub fn names_result(step: &Expr, names: &[SymId]) -> bool {
    struct Names<'a>(bool, bool, &'a [SymId]);
    impl Rewrite for Names<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            match expr {
                Expr::Ident(name, _) => self.0 |= self.2.contains(name),
                Expr::IndexIdent(_) => self.1 = true,
                expr => walk_expr(self, expr),
            }
        }
    }
    if matches!(step, Expr::Lambda { .. } | Expr::Ident(..)) {
        return false;
    }
    let mut found = Names(false, false, names);
    found.expr(&mut step.clone());
    found.0 && !found.1
}

/// Does `expr` use an `it` that it does not bind itself? `binds(base, method)` says which steps bind it
/// in their arguments, as `keep` does.
pub fn names_element(expr: &Expr, binds: &dyn Fn(&Expr, SymId) -> bool) -> bool {
    struct Free<'a>(bool, &'a dyn Fn(&Expr, SymId) -> bool);
    impl Rewrite for Free<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            match expr {
                Expr::It(_) => self.0 = true,
                Expr::Lambda { .. } => {}
                Expr::Pipeline { base, method, .. } if (self.1)(base, *method) => self.expr(base),
                expr => walk_expr(self, expr),
            }
        }
        fn stmt(&mut self, stmt: &mut Stmt) {
            match stmt {
                Stmt::Each { iter, .. } => self.expr(iter),
                Stmt::When { subjects, .. } => {
                    for subject in subjects {
                        self.expr(subject);
                    }
                }
                stmt => walk_stmt(self, stmt),
            }
        }
    }
    let mut free = Free(false, binds);
    free.expr(&mut expr.clone());
    free.0
}

/// `xs.count(it > 3)` stands for `xs.count(|it| => it > 3)`. The checker found out where; this
/// writes the function out.
pub fn write_out_steps(module: &Module, steps: &HashSet<u64>, it: SymId, any: SymId) -> Module {
    struct Steps<'a> {
        steps: &'a HashSet<u64>,
        inside: Option<u64>,
        it: SymId,
        any: SymId,
    }
    impl Rewrite for Steps<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            let key = crate::meta::span_key(expr.span());
            if self.inside == Some(key) || !self.steps.contains(&key) {
                return walk_expr(self, expr);
            }
            let outer = self.inside.replace(key);
            walk_expr(self, expr);
            self.inside = outer;
            let body = std::mem::replace(expr, Expr::None(expr.span()));
            *expr = step_function(body, self.it, self.any);
        }
    }
    let mut module = module.clone();
    let mut steps = Steps {
        steps,
        inside: None,
        it,
        any,
    };
    for item in &mut module.items {
        match item {
            Item::Function(f) => walk_function(&mut steps, f),
            Item::Binding(b) => steps.expr(&mut b.value),
            Item::State(s) => steps.expr(&mut s.value),
            Item::Test(t) => steps.block(&mut t.body),
            Item::Struct(s) => {
                for default in s.fields.iter_mut().filter_map(|f| f.default.as_mut()) {
                    steps.expr(default);
                }
                for method in &mut s.methods {
                    walk_function(&mut steps, method);
                }
            }
            Item::Sum(s) => {
                for method in &mut s.methods {
                    walk_function(&mut steps, method);
                }
            }
            Item::Use(_) | Item::Trait(_) | Item::Macro(_) | Item::Extend(_) => {}
        }
    }
    module
}

/// `|it| => body`, at the end of the body: the place of the body stands for the body.
pub fn step_function(body: Expr, it: SymId, any: SymId) -> Expr {
    let mut span = body.span();
    span.lo = span.hi;
    Expr::Lambda {
        params: vec![Param {
            mutable: false,
            comptime: false,
            name: it,
            ty: TypeExpr::Named(any, span),
            span,
        }],
        ret: None,
        body: Box::new(FnBody::Expr(body)),
        captures: Vec::new(),
        span,
    }
}

pub fn walk_block<R: Rewrite + ?Sized>(r: &mut R, block: &mut Block) {
    r.span(&mut block.span);
    for stmt in &mut block.stmts {
        r.stmt(stmt);
    }
}

pub fn walk_body<R: Rewrite + ?Sized>(r: &mut R, body: &mut FnBody) {
    match body {
        FnBody::Expr(e) => r.expr(e),
        FnBody::Block(b) => r.block(b),
    }
}

pub fn walk_param<R: Rewrite + ?Sized>(r: &mut R, param: &mut Param) {
    r.binder(&mut param.name);
    r.ty(&mut param.ty);
    r.span(&mut param.span);
}

pub fn walk_function<R: Rewrite + ?Sized>(r: &mut R, f: &mut Function) {
    for param in &mut f.params {
        walk_param(r, param);
    }
    if let Some(ret) = &mut f.ret {
        r.ty(ret);
    }
    walk_body(r, &mut f.body);
    r.span(&mut f.span);
}

pub fn walk_member<R: Rewrite + ?Sized>(r: &mut R, member: &mut Member) {
    match &mut member.kind {
        MemberKind::Type { value: ty, .. } => {
            if let Some(ty) = ty {
                r.ty(ty);
            }
        }
        MemberKind::Const { ty, value } => {
            if let Some(ty) = ty {
                r.ty(ty);
            }
            if let Some(value) = value {
                r.expr(value);
            }
        }
    }
    r.span(&mut member.span);
}

/// Everything in `item`.
pub fn walk_item<R: Rewrite + ?Sized>(r: &mut R, item: &mut Item) {
    match item {
        Item::Struct(s) | Item::Extend(s) => {
            if let Some(refinement) = &mut s.refinement {
                r.ty(&mut refinement.base);
                r.expr(&mut refinement.cond);
            }
            for member in &mut s.members {
                walk_member(r, member);
            }
            for field in &mut s.fields {
                r.ty(&mut field.ty);
                if let Some(default) = &mut field.default {
                    r.expr(default);
                }
            }
            for method in &mut s.methods {
                r.function(method);
            }
        }
        Item::Sum(s) => {
            for (_, ty) in s.variants.iter_mut().flat_map(|v| &mut v.fields) {
                r.ty(ty);
            }
            for member in &mut s.members {
                walk_member(r, member);
            }
            for method in &mut s.methods {
                r.function(method);
            }
        }
        Item::Trait(t) => {
            for member in &mut t.members {
                walk_member(r, member);
            }
            for method in &mut t.methods {
                for param in &mut method.params {
                    walk_param(r, param);
                }
                if let Some(ret) = &mut method.ret {
                    r.ty(ret);
                }
                if let Some(body) = &mut method.body {
                    walk_body(r, body);
                }
            }
        }
        Item::Function(f) => r.function(f),
        Item::Binding(b) => {
            if let Some(ty) = &mut b.ty {
                r.ty(ty);
            }
            r.expr(&mut b.value);
        }
        Item::State(s) => {
            if let Some(ty) = &mut s.ty {
                r.ty(ty);
            }
            r.expr(&mut s.value);
        }
        Item::Test(t) => r.block(&mut t.body),
        Item::Use(_) | Item::Macro(_) => {}
    }
}

pub fn walk_type<R: Rewrite + ?Sized>(r: &mut R, ty: &mut TypeExpr) {
    match ty {
        TypeExpr::Named(name, span) => {
            r.word(name);
            r.span(span);
        }
        TypeExpr::Path(path, span) => {
            for name in path {
                r.word(name);
            }
            r.span(span);
        }
        TypeExpr::Type(span) => r.span(span),
        TypeExpr::Member(inner, name, span) => {
            r.ty(inner);
            r.word(name);
            r.span(span);
        }
        TypeExpr::Map(key, value, span) => {
            r.ty(key);
            r.ty(value);
            r.span(span);
        }
        TypeExpr::Optional(inner, span)
        | TypeExpr::List(inner, span)
        | TypeExpr::Error(inner, span)
        | TypeExpr::Chan(inner, span)
        | TypeExpr::Code(inner, span) => {
            r.ty(inner);
            r.span(span);
        }
        TypeExpr::Apply {
            module,
            name,
            args,
            span,
        } => {
            if let Some(module) = module {
                r.word(module);
            }
            r.word(name);
            for arg in args {
                r.ty(arg);
            }
            r.span(span);
        }
    }
}

pub fn walk_stmt<R: Rewrite + ?Sized>(r: &mut R, stmt: &mut Stmt) {
    match stmt {
        Stmt::Binding(b) => {
            r.expr(&mut b.value);
            if let Some(ty) = &mut b.ty {
                r.ty(ty);
            }
            r.binder(&mut b.name);
            r.span(&mut b.span);
        }
        Stmt::Destructure {
            fields,
            value,
            span,
        } => {
            r.expr(value);
            for (field, local) in fields {
                r.word(field);
                r.binder(local);
            }
            r.span(span);
        }
        Stmt::Expr(e) => r.expr(e),
        Stmt::Fail(e, span) | Stmt::Claim { value: e, span, .. } => {
            r.expr(e);
            r.span(span);
        }
        Stmt::Return(e, span) | Stmt::Panic(e, span) => {
            if let Some(e) = e {
                r.expr(e);
            }
            r.span(span);
        }
        Stmt::Ensure {
            cond,
            else_block,
            span,
        } => {
            r.expr(cond);
            r.block(else_block);
            r.span(span);
        }
        Stmt::Each {
            iter,
            bindings,
            body,
            span,
            mutable: _,
            parallel: _,
            attrs: _,
        } => {
            r.expr(iter);
            for binding in bindings {
                r.binder(&mut binding.name);
                if let Some(ty) = &mut binding.ty {
                    r.word(ty);
                }
            }
            r.block(body);
            r.span(span);
        }
        Stmt::While { cond, body, span } => {
            r.expr(cond);
            r.block(body);
            r.span(span);
        }
        Stmt::Loop { body, span } | Stmt::Scope { body, span } => {
            r.block(body);
            r.span(span);
        }
        Stmt::Break(span) | Stmt::Continue(span) => r.span(span),
        Stmt::MultiAssign {
            targets,
            values,
            span,
        } => {
            for value in values {
                r.expr(value);
            }
            for target in targets {
                if let Expr::Ident(name, _) = target {
                    r.binder(name);
                }
                r.expr(target);
            }
            r.span(span);
        }
        Stmt::Guarded { stmt, cond, span } => {
            r.expr(cond);
            r.stmt(stmt);
            r.span(span);
        }
        Stmt::When {
            subjects,
            arms,
            span,
        } => {
            for subject in subjects {
                r.expr(subject);
            }
            for arm in arms {
                r.arm(arm);
            }
            r.span(span);
        }
        Stmt::Comptime(comptime) => match comptime {
            ComptimeStmt::Block(body, span) => {
                r.block(body);
                r.span(span);
            }
            ComptimeStmt::If {
                cond,
                then_block,
                else_block,
                span,
            } => {
                r.expr(cond);
                r.block(then_block);
                if let Some(block) = else_block {
                    r.block(block);
                }
                r.span(span);
            }
            ComptimeStmt::Each {
                name,
                iter,
                body,
                span,
            } => {
                r.expr(iter);
                r.binder(name);
                r.block(body);
                r.span(span);
            }
        },
    }
}

pub fn walk_arm<R: Rewrite + ?Sized>(r: &mut R, arm: &mut WhenArm) {
    r.pattern(&mut arm.pattern);
    r.expr(&mut arm.body);
    r.span(&mut arm.span);
}

pub fn walk_pattern<R: Rewrite + ?Sized>(r: &mut R, pattern: &mut WhenPattern) {
    match pattern {
        WhenPattern::Else => {}
        WhenPattern::Expr(e) | WhenPattern::After(e) => r.expr(e),
        WhenPattern::VariantBind {
            sum,
            args,
            variant,
            fields,
            span,
        } => {
            r.word(sum);
            for arg in args {
                r.ty(arg);
            }
            r.word(variant);
            for (field, local) in fields {
                r.word(field);
                r.binder(local);
            }
            r.span(span);
        }
        WhenPattern::Tuple { elems, span } => {
            for elem in elems {
                r.pattern(elem);
            }
            r.span(span);
        }
    }
}

fn walk_fields<R: Rewrite + ?Sized>(r: &mut R, fields: &mut [RecordField]) {
    for field in fields {
        // `{host}` names its field after the variable, whatever becomes of that.
        if field.name.is_none()
            && let Expr::Ident(name, _) = &field.value
        {
            field.name = Some(*name);
        }
        if let Some(name) = &mut field.name {
            r.word(name);
        }
        r.expr(&mut field.value);
        r.span(&mut field.span);
    }
}

pub fn walk_expr<R: Rewrite + ?Sized>(r: &mut R, expr: &mut Expr) {
    match expr {
        Expr::Ident(name, span) | Expr::ComptimeRef { name, span } => {
            r.word(name);
            r.span(span);
        }
        Expr::Int(_, span)
        | Expr::Float(_, span)
        | Expr::Bool(_, span)
        | Expr::String(_, span)
        | Expr::None(span)
        | Expr::It(span)
        | Expr::IndexIdent(span)
        | Expr::ErrIdent(span)
        | Expr::GoalType(span)
        | Expr::Embed { span, .. } => r.span(span),
        Expr::MacroCall(call) => r.span(&mut call.span),
        Expr::Applied { args, expr, span } => {
            for arg in args {
                r.ty(arg);
            }
            r.expr(expr);
            r.span(span);
        }
        Expr::Binary {
            left, right, span, ..
        }
        | Expr::Or { left, right, span } => {
            r.expr(left);
            r.expr(right);
            r.span(span);
        }
        Expr::Assign {
            target,
            value,
            span,
            ..
        } => {
            r.expr(target);
            r.expr(value);
            r.span(span);
        }
        Expr::Unary {
            expr: inner, span, ..
        }
        | Expr::Await(inner, span)
        | Expr::Spawn { body: inner, span }
        | Expr::Shared { value: inner, span }
        | Expr::Duration {
            value: inner, span, ..
        }
        | Expr::Quote { body: inner, span }
        | Expr::Splice { code: inner, span } => {
            r.expr(inner);
            r.span(span);
        }
        Expr::Field { base, field, span } => {
            r.expr(base);
            r.word(field);
            r.span(span);
        }
        Expr::Chan {
            elem_ty,
            capacity,
            span,
        } => {
            r.ty(elem_ty);
            r.expr(capacity);
            r.span(span);
        }
        Expr::Call {
            callee, args, span, ..
        } => {
            r.expr(callee);
            for arg in args {
                r.expr(arg);
            }
            r.span(span);
        }
        Expr::Pipeline {
            base,
            method,
            free,
            args,
            span,
        } => {
            r.expr(base);
            r.word(method);
            if let Some(free) = free {
                r.word(free);
            }
            for arg in args {
                r.expr(arg);
            }
            r.span(span);
        }
        Expr::Array(items, span) | Expr::Text(items, span) => {
            for item in items {
                r.expr(item);
            }
            r.span(span);
        }
        Expr::NamedVariant {
            sum,
            variant,
            args,
            span,
        } => {
            r.word(sum);
            r.word(variant);
            for arg in args {
                r.expr(arg);
            }
            r.span(span);
        }
        Expr::Slice {
            base,
            start,
            end,
            span,
        } => {
            r.expr(base);
            r.expr(start);
            r.expr(end);
            r.span(span);
        }
        Expr::Index { base, index, span } => {
            r.expr(base);
            r.expr(index);
            r.span(span);
        }
        Expr::ComptimeField { base, field, span } => {
            r.expr(base);
            r.expr(field);
            r.span(span);
        }
        Expr::ArrayRepeat { value, len, span } => {
            r.expr(value);
            r.expr(len);
            r.span(span);
        }
        Expr::Range { start, end, span } => {
            r.expr(start);
            r.expr(end);
            r.span(span);
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
            span,
        } => {
            r.expr(cond);
            r.expr(then_expr);
            r.expr(else_expr);
            r.span(span);
        }
        Expr::Map(entries, span) => {
            for entry in entries {
                match &mut entry.key {
                    MapKey::Expr(key) => r.expr(key),
                    MapKey::Ident(name) => r.word(name),
                    MapKey::String(_) => {}
                }
                r.expr(&mut entry.value);
            }
            r.span(span);
        }
        Expr::StructLit {
            module,
            name,
            fields,
            span,
        } => {
            for name in [module, name].into_iter().flatten() {
                r.word(name);
            }
            walk_fields(r, fields);
            r.span(span);
        }
        Expr::Record(fields, span) | Expr::InferredStruct { fields, span } => {
            walk_fields(r, fields);
            r.span(span);
        }
        Expr::If {
            cond,
            then_block,
            else_block,
            span,
        }
        | Expr::ComptimeIf {
            cond,
            then_block,
            else_block,
            span,
        } => {
            r.expr(cond);
            r.block(then_block);
            if let Some(block) = else_block {
                r.block(block);
            }
            r.span(span);
        }
        Expr::Block(block) => r.block(block),
        Expr::ComptimeBlock { body, span } => {
            r.block(body);
            r.span(span);
        }
        Expr::OrErr { left, body, span } => {
            r.expr(left);
            r.block(body);
            r.span(span);
        }
        Expr::ComptimeEach {
            name,
            iter,
            body,
            span,
        } => {
            r.expr(iter);
            r.binder(name);
            r.block(body);
            r.span(span);
        }
        Expr::Lambda {
            params,
            ret,
            body,
            captures: _,
            span,
        } => {
            for param in params {
                walk_param(r, param);
            }
            if let Some(ret) = ret {
                r.ty(ret);
            }
            walk_body(r, body);
            r.span(span);
        }
        Expr::Panic { message, span } => {
            if let Some(message) = message {
                r.expr(message);
            }
            r.span(span);
        }
    }
}
