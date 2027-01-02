//! `#replace(function, |args| …)` in a test: until the test ends, every call of the function runs
//! the closure instead.
//!
//! A replaced function gets a `state` for the closure, which it looks at first:
//!
//! ```text
//! state fetch$replaced: Fn[str, str!]? = none
//! fetch(url: str) : str! {
//!     fetch$with = fetch$replaced
//!     ensure fetch$with == none else { return fetch$with(url) }
//!     …
//! }
//! ```
//!
//! Every test begins with `none` in all of them. Only builds that run tests have any of this.

use std::collections::BTreeMap;

use super_core::names::plain;
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId};

use crate::ast::*;
use crate::walk::{Rewrite, walk_item, walk_stmt};

/// The position of the function in the items, and in the methods of its type.
type Place = (usize, Option<usize>);

pub(crate) fn apply(
    module: &mut Module,
    runs_tests: bool,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    let mut wanted = Vec::new();
    for (item, of) in module.items.iter().enumerate() {
        let Item::Test(test) = of else { continue };
        for (at, stmt) in test.body.stmts.iter().enumerate() {
            if let Some((target, closure, span)) = replacement(stmt, interner) {
                let count = match closure {
                    Expr::Lambda { params, .. } => Some(params.len()),
                    _ => None,
                };
                let place = place_of(module, target, count);
                wanted.push((item, at, place, target.clone(), span));
            }
        }
    }
    let mut misplaced = Misplaced {
        interner,
        found: Vec::new(),
    };
    for item in &mut module.items {
        if let Item::Test(test) = item {
            for stmt in &mut test.body.stmts {
                match replacement(stmt, misplaced.interner) {
                    None => misplaced.stmt(stmt),
                    Some(_) => walk_stmt(&mut misplaced, stmt),
                }
            }
        } else {
            walk_item(&mut misplaced, item);
        }
    }
    for span in misplaced.found {
        diagnostics.error_help(
            DiagnosticKind::Type,
            span,
            "`#replace` belongs directly in a `test` block",
            "write it as a line of its own there; it holds until the test ends",
        );
    }
    if wanted.is_empty() {
        return;
    }
    let mut slots: BTreeMap<Place, SymId> = BTreeMap::new();
    let mut dropped = Vec::new();
    for (item, at, place, target, span) in wanted {
        let problem = match place {
            None => Some((
                "`#replace` needs a function, as in `#replace(fetch, |url| …)`".to_owned(),
                "write the name of a function, or `Type.method`",
            )),
            Some(place) => {
                let f = function(module, place);
                let of_types = f
                    .params
                    .iter()
                    .any(|p| p.comptime || matches!(p.ty, TypeExpr::Type(_)));
                (of_types || !f.generics.is_empty()).then(|| {
                    let name = plain(interner.resolve(f.name)).into_owned();
                    (
                        format!("`{name}` has type parameters, so one closure cannot replace it"),
                        "replace a function that calls it",
                    )
                })
            }
        };
        if let Some((message, help)) = problem {
            diagnostics.error_help(DiagnosticKind::Type, target.span(), message, help);
            dropped.push((item, at, span));
            continue;
        }
        let place = place.expect("checked above");
        let slot = match slots.get(&place) {
            Some(slot) => *slot,
            None => {
                let name = interner.resolve(function(module, place).name).to_owned();
                let slot = interner.intern(&format!("{name}$replaced{}", slots.len()));
                slots.insert(place, slot);
                slot
            }
        };
        let ty = type_of(function(module, place), span, interner);
        let Item::Test(test) = &mut module.items[item] else {
            unreachable!("it was a test")
        };
        let Stmt::Expr(Expr::Call { args, .. }) = &mut test.body.stmts[at] else {
            unreachable!("it was a call")
        };
        let closure = args.pop().expect("two arguments");
        // Through a variable with the type of the function, which says what is wrong with it.
        let with = interner.intern(&format!("{}$new{at}", interner.resolve(slot)));
        let Stmt::Binding(mut binding) = bind(with, closure, span, interner) else {
            unreachable!("it is a binding")
        };
        binding.ty = Some(ty);
        let value = if runs_tests {
            store(slot, Expr::Ident(with, span), span)
        } else {
            Stmt::Expr(Expr::Ident(with, span))
        };
        let both = Block {
            stmts: vec![Stmt::Binding(binding), value],
            span,
        };
        test.body.stmts[at] = Stmt::Expr(Expr::Block(both));
    }
    for (item, at, span) in dropped {
        if let Item::Test(test) = &mut module.items[item] {
            test.body.stmts[at] = Stmt::Expr(Expr::None(span));
        }
    }
    if !runs_tests {
        return;
    }
    for item in &mut module.items {
        if let Item::Test(test) = item {
            let nothing = slots
                .values()
                .map(|slot| store(*slot, Expr::None(test.span), test.span));
            let nothing: Vec<Stmt> = nothing.collect();
            // The parameters of the test stand first.
            let first = test.cases;
            test.body.stmts.splice(first..first, nothing);
        }
    }
    let docs = interner.intern("");
    let mut states = Vec::new();
    for (place, slot) in slots {
        let with = format!("{}$with", interner.resolve(slot));
        let with = interner.intern(&with);
        let span = function(module, place).span;
        let ty = type_of(function(module, place), span, interner);
        states.push(Item::State(StateDef {
            name: slot,
            ty: Some(TypeExpr::Optional(Box::new(ty), span)),
            value: Expr::None(span),
            span,
            docs,
        }));
        let f = function(module, place);
        let call = Expr::Call {
            callee: Box::new(Expr::Ident(with, span)),
            args: f.params.iter().map(|p| Expr::Ident(p.name, span)).collect(),
            punning: false,
            span,
        };
        let is_none = Expr::Binary {
            op: BinOp::Eq,
            left: Box::new(Expr::Ident(with, span)),
            right: Box::new(Expr::None(span)),
            span,
        };
        let first = [
            bind(with, Expr::Ident(slot, span), span, interner),
            Stmt::Ensure {
                cond: is_none,
                else_block: Block {
                    stmts: vec![Stmt::Return(Some(call), span)],
                    span,
                },
                span,
            },
        ];
        let f = function_mut(module, place);
        let body = std::mem::replace(&mut f.body, FnBody::Expr(Expr::None(span)));
        let mut block = match body {
            FnBody::Block(block) => block,
            FnBody::Expr(value) => Block {
                span: value.span(),
                stmts: vec![Stmt::Expr(value)],
            },
        };
        block.stmts.splice(0..0, first);
        f.body = FnBody::Block(block);
    }
    module.items.splice(0..0, states);
}

/// `Fn[Params…, Ret]` for `f`.
fn type_of(f: &Function, span: Span, interner: &mut Interner) -> TypeExpr {
    let any = interner.intern("_");
    let mut args: Vec<TypeExpr> = f.params.iter().map(|p| p.ty.clone()).collect();
    // `self` has the type whose method it is.
    if let (Some(owner), Some(first)) = (f.owner, f.params.first())
        && matches!(first.ty, TypeExpr::Named(name, _) if name == any)
        && interner.resolve(first.name) == "self"
    {
        args[0] = TypeExpr::Named(owner, span);
    }
    args.push(f.ret.clone().unwrap_or(TypeExpr::Named(any, span)));
    TypeExpr::Apply {
        module: None,
        name: interner.intern("Fn"),
        args,
        span,
    }
}

/// `#replace(function, closure)`: the function, the closure, and where it is.
fn replacement<'a>(stmt: &'a Stmt, interner: &Interner) -> Option<(&'a Expr, &'a Expr, Span)> {
    let Stmt::Expr(Expr::Call {
        callee, args, span, ..
    }) = stmt
    else {
        return None;
    };
    let Expr::ComptimeRef { name, .. } = callee.as_ref() else {
        return None;
    };
    let [target, closure] = args.as_slice() else {
        return None;
    };
    (plain(interner.resolve(*name)) == "replace").then_some((target, closure, *span))
}

/// The function that `target` names: of several, the one with `count` parameters, or the first.
fn place_of(module: &Module, target: &Expr, count: Option<usize>) -> Option<Place> {
    let (owner, name) = match target {
        Expr::Ident(name, _) => (None, *name),
        Expr::Field { base, field, .. } => match base.as_ref() {
            Expr::Ident(owner, _) => (Some(*owner), *field),
            _ => return None,
        },
        _ => return None,
    };
    let mut found = Vec::new();
    for (at, item) in module.items.iter().enumerate() {
        let methods = match (item, owner) {
            (Item::Function(f), _) if f.name == name && (owner.is_none() || f.owner == owner) => {
                found.push((at, None));
                continue;
            }
            (Item::Struct(s) | Item::Extend(s), Some(owner)) if s.name == owner => &s.methods,
            (Item::Sum(s), Some(owner)) if s.name == owner => &s.methods,
            _ => continue,
        };
        let named = methods.iter().enumerate().filter(|(_, m)| m.name == name);
        found.extend(named.map(|(method, _)| (at, Some(method))));
    }
    let fits = |place: &&Place| Some(function(module, **place).params.len()) == count;
    found.iter().find(fits).or(found.first()).copied()
}

fn function(module: &Module, (item, method): Place) -> &Function {
    match (&module.items[item], method) {
        (Item::Struct(s) | Item::Extend(s), Some(at)) => &s.methods[at],
        (Item::Sum(s), Some(at)) => &s.methods[at],
        (Item::Function(f), _) => f,
        _ => unreachable!("`place_of` found a function there"),
    }
}

fn function_mut(module: &mut Module, (item, method): Place) -> &mut Function {
    match (&mut module.items[item], method) {
        (Item::Struct(s) | Item::Extend(s), Some(at)) => &mut s.methods[at],
        (Item::Sum(s), Some(at)) => &mut s.methods[at],
        (Item::Function(f), _) => f,
        _ => unreachable!("`place_of` found a function there"),
    }
}

/// `slot = value`.
fn store(slot: SymId, value: Expr, span: Span) -> Stmt {
    Stmt::Expr(Expr::Assign {
        op: AssignOp::Assign,
        target: Box::new(Expr::Ident(slot, span)),
        value: Box::new(value),
        span,
    })
}

/// `name = value`, a new variable.
fn bind(name: SymId, value: Expr, span: Span, interner: &mut Interner) -> Stmt {
    Stmt::Binding(Binding {
        exported: false,
        mutable: false,
        comptime: false,
        name,
        ty: None,
        value,
        span,
        attrs: Vec::new(),
        docs: interner.intern(""),
    })
}

/// Finds the ones that are not lines of a test.
struct Misplaced<'a> {
    interner: &'a Interner,
    found: Vec<Span>,
}

impl Rewrite for Misplaced<'_> {
    fn stmt(&mut self, stmt: &mut Stmt) {
        if let Some((_, closure, span)) = replacement(stmt, self.interner)
            && matches!(closure, Expr::Lambda { .. })
        {
            self.found.push(span);
            *stmt = Stmt::Expr(Expr::None(span));
        }
        walk_stmt(self, stmt);
    }
}
