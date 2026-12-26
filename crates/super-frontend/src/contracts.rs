//! Contracts of functions: `#requires(…)` and `#ensures(…)`.
//!
//! What a function requires is checked when it is called, in every build. What it ensures becomes
//! a law beside the function, `name.contract`, which `super verify` proves or tests: for all
//! arguments that meet the requirements, the call ends and the conditions hold for its `result`.
//! A caller that breaks a requirement panics, so the laws about that caller find it too.

use std::collections::HashSet;

use super_core::{DiagnosticKind, Diagnostics, Interner, OF_CONTRACT, Span, SymId};

use crate::meta::Remark;
use crate::walk::{Rewrite, walk_expr, walk_function, walk_type};

use crate::ast::{
    BinOp, Binding, Block, Expr, FnBody, Function, Item, MetaAttr, MetaAttrKind, Param, Stmt,
    TraitMethod, TypeExpr, TypeParam, UnOp,
};

/// The name of the returned value in `#ensures`.
const RESULT: &str = "result";
/// The mark of the positions in the law's copy of a requirement.
const COPY: u32 = 0x5A5A_5A5A;
/// In front of the name of an `@` parameter: its value before the call.
const BEFORE: &str = "old_";

pub(crate) struct Contracts<'a> {
    pub interner: &'a mut Interner,
    pub diagnostics: &'a mut Diagnostics,
    /// The names of the laws so far: functions of one name differ in their parameters only.
    pub names: &'a mut HashSet<String>,
    /// How many positions `at` has made.
    pub made: u32,
}

impl Contracts<'_> {
    /// The contract of a method that a trait supplies. Which types will have it is not known
    /// here, so there is nothing to state a law about.
    pub fn apply_to_trait(&mut self, method: &mut TraitMethod) {
        let contract = method
            .attrs
            .iter()
            .filter(|a| matches!(a.kind, MetaAttrKind::Requires(_) | MetaAttrKind::Ensures(_)));
        let wrong = contract
            .filter(|a| method.body.is_none() || matches!(a.kind, MetaAttrKind::Ensures(_)));
        for attr in wrong {
            let message = match method.body {
                None => "a contract belongs to a method with a body",
                Some(_) => "`#ensures` belongs to the method of a type, where it can be checked",
            };
            self.diagnostics
                .error(DiagnosticKind::Type, attr.span, message);
        }
        let Some(body) = method.body.take() else {
            return;
        };
        let mut f = Function {
            exported: false,
            private: false,
            name: method.name,
            owner: None,
            generics: Vec::new(),
            params: Vec::new(),
            ret: None,
            body,
            span: method.span,
            attrs: std::mem::take(&mut method.attrs),
            docs: method.docs,
        };
        f.attrs
            .retain(|a| !matches!(a.kind, MetaAttrKind::Ensures(_)));
        self.apply(&mut f, &[]);
        method.body = Some(f.body);
        method.attrs = f.attrs;
        method.docs = f.docs;
    }

    /// Build the contract into `f`, and make the law that states what it ensures. `of` are the
    /// parameters of the type that `f` belongs to.
    pub fn apply(&mut self, f: &mut Function, of: &[TypeParam]) -> Option<Item> {
        let (contract, attrs): (Vec<MetaAttr>, _) = std::mem::take(&mut f.attrs)
            .into_iter()
            .partition(|a| matches!(a.kind, MetaAttrKind::Requires(_) | MetaAttrKind::Ensures(_)));
        f.attrs = attrs;
        let first = contract.first()?.span;
        self.describe(f, &contract);
        let (mut requires, mut ensures) = (Vec::new(), Vec::new());
        for attr in contract {
            match attr.kind {
                MetaAttrKind::Requires(cond) => requires.push((*cond, attr.raw)),
                MetaAttrKind::Ensures(cond) => ensures.push((*cond, attr.raw)),
                _ => {}
            }
        }
        // The law sees the function as it was written, and calls the one with the checks.
        let law = (!ensures.is_empty())
            .then(|| self.law(f, &requires, ensures, first))
            .flatten()
            .and_then(|law| self.about_integers(law, f, of));
        self.check_on_entry(f, requires);
        law
    }

    /// The contract is part of what the documentation says about a function.
    fn describe(&mut self, f: &mut Function, contract: &[MetaAttr]) {
        let mut docs = self.interner.resolve(f.docs).to_owned();
        for attr in contract {
            if !docs.is_empty() {
                docs.push('\n');
            }
            docs.push_str(&format!("`#{}`", self.interner.resolve(attr.raw)));
        }
        f.docs = self.interner.intern(&docs);
    }

    /// A position for a part of the program that nobody wrote. Types are kept by position, so no
    /// two parts may share one.
    fn at(&mut self, span: Span) -> Span {
        self.made = self.made.wrapping_add(1);
        span.with_expansion_mark(OF_CONTRACT | self.made)
    }

    fn check_on_entry(&mut self, f: &mut Function, requires: Vec<(Expr, SymId)>) {
        if requires.is_empty() {
            return;
        }
        let name = self.interner.resolve(f.name).to_owned();
        let mut stmts: Vec<Stmt> = Vec::with_capacity(requires.len() + 1);
        for (cond, text) in requires {
            let span = cond.span();
            let message = format!("{name}: {} is false", self.interner.resolve(text));
            let message = self.literal(&message);
            stmts.push(Stmt::Ensure {
                cond,
                else_block: Block {
                    stmts: vec![Stmt::Panic(
                        Some(Expr::String(message, self.at(span))),
                        span,
                    )],
                    span,
                },
                span,
            });
        }
        match &mut f.body {
            FnBody::Block(block) => {
                stmts.append(&mut block.stmts);
                block.stmts = stmts;
            }
            FnBody::Expr(value) => {
                let span = value.span();
                let value = std::mem::replace(value, Expr::None(span));
                stmts.push(Stmt::Expr(value));
                f.body = FnBody::Expr(Expr::Block(Block {
                    stmts,
                    span: self.at(span),
                }));
            }
        }
    }

    /// `text` as it stands between quotes.
    fn literal(&mut self, text: &str) -> SymId {
        let raw = crate::text::encode(text);
        self.interner.intern(&raw)
    }

    fn law(
        &mut self,
        f: &Function,
        requires: &[(Expr, SymId)],
        ensures: Vec<(Expr, SymId)>,
        span: Span,
    ) -> Option<Item> {
        let result = self.interner.intern(RESULT);
        for param in &f.params {
            let name = self.interner.resolve(param.name).to_owned();
            let problem = if param.comptime || matches!(param.ty, TypeExpr::Type(_)) {
                format!("`#ensures` cannot speak about the compile-time parameter `{name}`")
            } else if param.name == result {
                "`result` is the returned value in `#ensures`; name the parameter differently"
                    .to_owned()
            } else if param.name == f.name && f.owner.is_none() {
                format!(
                    "`#ensures` needs a parameter name other than that of the function, `{name}`"
                )
            } else if let Some(changed) = name.strip_prefix(BEFORE)
                && f.params
                    .iter()
                    .any(|p| p.mutable && self.interner.resolve(p.name) == changed)
            {
                format!(
                    "`{name}` is `{changed}` before the call in `#ensures`; name the parameter differently"
                )
            } else {
                continue;
            };
            self.diagnostics
                .error(DiagnosticKind::Type, param.span, problem);
            return None;
        }

        let mut params = Vec::with_capacity(f.params.len());
        let mut body = Vec::new();
        let mut args = Vec::with_capacity(f.params.len());
        for param in &f.params {
            let value = Expr::Ident(param.name, self.at(span));
            if !param.mutable {
                params.push(param.clone());
                args.push(value);
                continue;
            }
            let before = format!("{BEFORE}{}", self.interner.resolve(param.name));
            let before = self.interner.intern(&before);
            params.push(Param {
                mutable: false,
                name: before,
                ..param.clone()
            });
            let copy = Expr::Ident(before, self.at(span));
            body.push(self.bind(param.name, copy, span));
            args.push(marked(value, self.at(span)));
        }
        let receiver = f
            .params
            .first()
            .is_some_and(|p| self.interner.resolve(p.name) == "self");
        let call = if let Some(owner) = f.owner
            && !receiver
        {
            // `Account.open(id)`: a function in the type, without a value of it.
            Expr::Pipeline {
                base: Box::new(Expr::Ident(owner, self.at(span))),
                method: f.name,
                args,
                span: self.at(span),
            }
        } else if f.owner.is_some() {
            args.remove(0);
            let call = Expr::Pipeline {
                base: Box::new(Expr::Ident(f.params[0].name, self.at(span))),
                method: f.name,
                args,
                span: self.at(span),
            };
            if f.params[0].mutable {
                marked(call, self.at(span))
            } else {
                call
            }
        } else {
            Expr::Call {
                callee: Box::new(Expr::Ident(f.name, self.at(span))),
                args,
                punning: false,
                span: self.at(span),
            }
        };
        let mut description = Vec::with_capacity(ensures.len());
        // Marked, so that a condition may leave the result out.
        let here = self.at(span);
        let mut then = vec![self.bind(result, call, here)];
        let assert = self.interner.intern("assert_eq");
        for (cond, text) in ensures {
            description.push(self.interner.resolve(text).to_owned());
            let span = cond.span();
            // `!` accepts a bool only.
            let broken = Expr::Unary {
                op: UnOp::Not,
                expr: Box::new(cond),
                span: self.at(span),
            };
            then.push(Stmt::Expr(Expr::Call {
                callee: Box::new(Expr::Ident(assert, self.at(span))),
                args: vec![broken, Expr::Bool(false, self.at(span))],
                punning: false,
                span: self.at(span),
            }));
        }
        let mut requirement: Option<Expr> = None;
        for (cond, _) in requires {
            // The function keeps the original.
            let mut cond = cond.clone();
            Remark(COPY).expr(&mut cond);
            requirement = Some(match requirement {
                None => cond,
                Some(before) => Expr::Binary {
                    op: BinOp::And,
                    left: Box::new(before),
                    right: Box::new(cond),
                    span: self.at(span),
                },
            });
        }
        match requirement {
            None => body.append(&mut then),
            Some(cond) => body.push(Stmt::Expr(Expr::If {
                cond: Box::new(cond),
                then_block: Block { stmts: then, span },
                else_block: None,
                span: self.at(span),
            })),
        }

        let mut name = match f.owner {
            Some(owner) => format!("{}.", self.interner.resolve(owner)),
            None => String::new(),
        };
        name.push_str(self.interner.resolve(f.name));
        name.push_str(".contract");
        let mut unique = name.clone();
        let mut number = 1;
        while !self.names.insert(unique.clone()) {
            number += 1;
            unique = format!("{name}{number}");
        }
        let description = self.literal(&description.join(", "));
        Some(Item::Function(Function {
            exported: false,
            private: false,
            name: self.interner.intern(&unique),
            owner: None,
            generics: f.generics.clone(),
            params,
            ret: None,
            body: FnBody::Block(Block { stmts: body, span }),
            span,
            attrs: vec![MetaAttr {
                kind: MetaAttrKind::Law { description },
                span,
                raw: self.interner.intern("law"),
            }],
            docs: self.interner.intern(""),
        }))
    }

    /// A law needs values. That of a generic function is about `i64`, which has every trait of
    /// the language itself.
    fn about_integers(&mut self, law: Item, f: &Function, of: &[TypeParam]) -> Option<Item> {
        let Item::Function(mut law) = law else {
            return Some(law);
        };
        if of.is_empty() && f.generics.is_empty() {
            return Some(Item::Function(law));
        }
        for param in of.iter().chain(&f.generics) {
            for bound in &param.bounds {
                let name = self.interner.resolve(*bound);
                if super_core::traits::core_trait(name).is_none() {
                    let message = format!(
                        "`#ensures` in generic code is checked for `i64`, which has no `{name}`; write a `#law` about a type that has it"
                    );
                    self.diagnostics
                        .error(DiagnosticKind::Type, law.span, message);
                    return None;
                }
            }
        }
        law.generics.clear();
        let mut integers = Integers {
            params: of.iter().chain(&f.generics).map(|p| p.name).collect(),
            integer: self.interner.intern("i64"),
            of: f.owner.filter(|_| !of.is_empty()).map(|o| (o, of.len())),
            call: (f.owner.is_none() && !f.generics.is_empty())
                .then_some((f.name, f.generics.len())),
        };
        walk_function(&mut integers, &mut law);
        Some(Item::Function(law))
    }

    fn bind(&mut self, name: SymId, value: Expr, span: Span) -> Stmt {
        Stmt::Binding(Binding {
            exported: false,
            mutable: false,
            comptime: false,
            name,
            ty: None,
            value,
            span,
            attrs: Vec::new(),
            docs: self.interner.intern(""),
        })
    }
}

/// Puts `i64` for every type parameter.
struct Integers {
    params: HashSet<SymId>,
    integer: SymId,
    /// The generic type that the function belongs to, and how many parameters it has.
    of: Option<(SymId, usize)>,
    /// The generic function itself.
    call: Option<(SymId, usize)>,
}

impl Integers {
    fn args(&self, count: usize, span: Span) -> Vec<TypeExpr> {
        vec![TypeExpr::Named(self.integer, span); count]
    }

    /// `Box.new(3)` and `Box{…}`: the generic type at the head of an expression.
    fn named(&self, expr: &Expr) -> Option<usize> {
        let is = |wanted: Option<(SymId, usize)>, name: &SymId| {
            wanted.filter(|(w, _)| w == name).map(|(_, count)| count)
        };
        match expr {
            Expr::StructLit { name, .. } => name.as_ref().and_then(|name| is(self.of, name)),
            Expr::NamedVariant { sum, .. } => is(self.of, sum),
            Expr::Pipeline { base, .. } | Expr::Field { base, .. } => match &**base {
                Expr::Ident(name, _) => is(self.of, name),
                _ => None,
            },
            Expr::Call { callee, .. } => match &**callee {
                Expr::Ident(name, _) => is(self.call, name),
                _ => None,
            },
            _ => None,
        }
    }
}

impl Rewrite for Integers {
    fn ty(&mut self, ty: &mut TypeExpr) {
        if let TypeExpr::Named(name, span) = ty {
            let span = *span;
            if self.params.contains(name) {
                *name = self.integer;
            } else if let Some((of, count)) = self.of
                && of == *name
            {
                *ty = TypeExpr::Apply {
                    module: None,
                    name: of,
                    args: self.args(count, span),
                    span,
                };
            }
            return;
        }
        walk_type(self, ty);
    }

    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::Applied { args, expr, .. } = expr {
            for arg in args {
                self.ty(arg);
            }
            // The types are there already.
            return walk_expr(self, expr);
        }
        walk_expr(self, expr);
        if let Some(count) = self.named(expr) {
            let span = expr.span();
            let inner = std::mem::replace(expr, Expr::None(span));
            *expr = Expr::Applied {
                args: self.args(count, span),
                expr: Box::new(inner),
                span,
            };
        }
    }
}

/// `@value`.
fn marked(value: Expr, span: Span) -> Expr {
    Expr::Unary {
        op: UnOp::MutRef,
        expr: Box::new(value),
        span,
    }
}
